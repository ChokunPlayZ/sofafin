//! Interface state and navigation: which screen is open, what is focused, and what each
//! key does. Contains no drawing code; the view reads this state after every change.

use crate::controller::{Controller, FILTERS, QUALITIES, SORTS, Shelf, Signal};
use crate::format;
use crate::i18n::{self, LANGUAGE_CODES, Language, Strings};
use crate::model::{Item, PlayOptions, Source};
use crate::playback::{AUTOMATIC, Method, OFF, TICKS};
use crate::player_ui::{NEXT_ANSWERS, PlayerUi, Prompt};
use crate::settings::PLAYBACK_MODES;
use crate::ui::{MenuItem, MenuKind, Zone};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Accept,
    Back,
    /// Pause during playback; details of the focused title elsewhere.
    Extra,
    Search,
    Settings,
    Info,
    Stats,
    PreviousTab,
    NextTab,
    Fullscreen,
    Keyboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Connecting,
    Onboarding,
    SignIn,
    Home,
    Library,
    Title,
    Settings,
    Player,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Focus {
    pub zone: Zone,
    /// Shelf or row number, for zones that repeat.
    pub row: usize,
    pub index: usize,
}

impl Focus {
    pub const NONE: Focus = Focus::new(Zone::None, 0, 0);
    pub const fn new(zone: Zone, row: usize, index: usize) -> Focus {
        Focus { zone, row, index }
    }
}

/// Something only the window can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Quit,
    SetFullscreen(bool),
    /// Show Steam's on-screen keyboard for the focused field.
    OpenKeyboard,
    CheckUpdates {
        manual: bool,
    },
    InstallUpdate,
    Restart,
    InstallSteam,
}

/// Text fields, in the order they are focused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Server,
    Username,
    Password,
    Search,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialog {
    Message,
    Exit,
    SignOut,
    Sort,
    /// What can be done with a title, opened by holding the select button on it.
    Item,
    /// Playback choices made before starting a title.
    Options,
    Quality,
    Audio,
    Subtitles,
    Info,
    Stop {
        resume: bool,
        mark_watched: bool,
    },
    Update,
    UpdateReady,
    SteamPrompt,
}

/// The select button, while it is over a title. Opening the title waits until it is let go,
/// because holding it opens a menu.
#[derive(Clone, Debug, Default, PartialEq)]
enum Hold {
    #[default]
    None,
    Waiting {
        since: f64,
        focus: Focus,
        item: String,
    },
    /// The menu has opened, and the button is still down.
    Opened,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateOffer {
    pub version: String,
    pub notes: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateProgress {
    #[default]
    Idle,
    Checking,
    Downloading(String),
    Ready(String),
}

#[derive(Clone, Debug)]
pub struct Popup {
    pub dialog: Dialog,
    pub index: usize,
    /// How far long text has been scrolled.
    pub scroll: f32,
}

/// An open title page. Pages stack while following links between titles.
#[derive(Clone, Debug)]
pub struct TitlePage {
    pub item: Rc<Item>,
    pub options: PlayOptions,
    pub season: usize,
    /// Season to select once the list has loaded.
    wanted_season: String,
    episodes: HashMap<usize, usize>,
    focus: Focus,
    /// Focus still has to move to the page's main action.
    unfocused: bool,
}

impl TitlePage {
    fn new(item: Item) -> TitlePage {
        TitlePage {
            item: Rc::new(item),
            options: PlayOptions::default(),
            season: 0,
            wanted_season: String::new(),
            episodes: HashMap::new(),
            focus: Focus::new(Zone::Lead, 0, 0),
            unfocused: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Play,
    Restart,
    Episodes,
    Browse,
    Favorite,
    Watched,
    Options,
    Series,
    Details,
}

/// The rows below a title page's heading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleRow {
    Seasons,
    Episodes,
    Following,
    Chapters,
    Cast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Scale,
    Language,
    Fullscreen,
    Mode,
    Limit,
    Hardware,
    SmartTracks,
    Themes,
    Volume,
    AutoUpdate,
    CheckUpdates,
    Steam,
    Account,
    SignOut,
    Exit,
}

pub const LETTERS: &str = "#ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const BITRATES: [i64; 6] = [4_000_000, 8_000_000, 20_000_000, 40_000_000, 80_000_000, 120_000_000];
/// Libraries smaller than this are quicker to scroll than to filter by letter.
const LETTERS_FROM: usize = 40;
const SEARCH_DELAY: f64 = 0.35;
/// Seconds to hold the select button for a title's menu. Pointers wait as long, in `CardView`.
const HOLD_TIME: f64 = 0.5;
/// Three lines of dialog text.
const TEXT_STEP: f32 = 66.0;
pub const GRID_PITCH: f32 = 164.0;
/// Distance from the window edge to content, in interface pixels.
pub const MARGIN: f32 = 56.0;

pub struct Shell {
    pub app: Controller,
    pub focus: Focus,
    pub popups: Vec<Popup>,
    pub player: PlayerUi,
    pub titles: Vec<TitlePage>,
    pub fields: [String; 3],
    pub search: Option<String>,
    pub remember: bool,
    pub gamepad: bool,
    /// Interface size after scaling.
    pub size: (f32, f32),
    /// How much of the open dialog's text does not fit.
    pub text_overflow: f32,
    pub now: f64,
    pub onboarding_step: usize,
    screen: Screen,
    settings_open: bool,
    /// Home and library focus return to where they were.
    home_shelf: String,
    home_index: HashMap<String, usize>,
    library_focus: Focus,
    settings_return: Option<Focus>,
    /// Focus moves to the content once it has loaded.
    awaiting_content: bool,
    /// When to search for what has been typed.
    search_due: Option<f64>,
    hold: Hold,
    /// The title that `Dialog::Item` is about.
    menu_item: Option<Rc<Item>>,
    effects: Vec<Effect>,
    pub update_offer: Option<UpdateOffer>,
    pub update_progress: UpdateProgress,
    pending_update_dialog: bool,
    pending_update_ready: bool,
    pub steam_available: bool,
    pub steam_installed: bool,
    pub steam_installing: bool,
    steam_prompted: bool,
    pending_steam_prompt: bool,
}

impl Shell {
    pub fn new(app: Controller) -> Shell {
        let fields = [app.settings.get("server").to_string(), app.settings.get("username").to_string(), String::new()];
        let mut shell = Shell {
            app,
            focus: Focus::NONE,
            popups: Vec::new(),
            player: PlayerUi::default(),
            titles: Vec::new(),
            fields,
            search: None,
            remember: false,
            gamepad: false,
            size: (1280.0, 800.0),
            text_overflow: 0.0,
            now: 0.0,
            onboarding_step: 0,
            screen: Screen::Connecting,
            settings_open: false,
            home_shelf: String::new(),
            home_index: HashMap::new(),
            library_focus: Focus::new(Zone::Grid, 0, 0),
            settings_return: None,
            awaiting_content: true,
            search_due: None,
            hold: Hold::None,
            menu_item: None,
            effects: Vec::new(),
            update_offer: None,
            update_progress: UpdateProgress::Idle,
            pending_update_dialog: false,
            pending_update_ready: false,
            steam_available: false,
            steam_installed: false,
            steam_installing: false,
            steam_prompted: false,
            pending_steam_prompt: false,
        };
        shell.settle();
        shell
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }
    pub fn language(&self) -> Language {
        Language::resolve(self.app.settings.language())
    }
    pub fn tr(&self) -> &'static Strings {
        i18n::strings(self.language())
    }
    pub fn effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }
    pub fn dialog(&self) -> Option<Dialog> {
        self.popups.last().map(|popup| popup.dialog)
    }
    /// Whether the seek bar is focused, so the stick scrubs instead of navigating.
    pub fn scrubbing(&self) -> bool {
        self.screen == Screen::Player && self.popups.is_empty() && self.focus.zone == Zone::Seek
    }
    pub fn playing(&self) -> bool {
        self.app.player.active() || self.app.playback_pending()
    }

    /// Advances requests, playback, and timers. `now` is in seconds. Returns whether
    /// anything changed.
    pub fn tick(&mut self, now: f64) -> bool {
        let mut changed = false;
        self.now = now;
        self.app.tick(now);
        while let Some(signal) = self.app.next_signal() {
            changed = true;
            match signal {
                Signal::BrowsingReady => self.content_ready(),
                Signal::Details => self.title_changed(),
                _ => {}
            }
        }
        if self.search_due.is_some_and(|due| now >= due) {
            changed = true;
            self.run_search();
        }
        self.settle();
        if let Hold::Waiting { since, .. } = &self.hold
            && now - since >= HOLD_TIME
        {
            changed = true;
            let item = self.held_item();
            self.hold = Hold::Opened;
            if let Some(item) = item {
                self.open_item_menu(item);
            }
        }
        if self.screen == Screen::Player {
            self.tick_player();
        }
        changed
    }

    /// Brings the screen and focus in line with the application's state.
    pub(crate) fn settle(&mut self) {
        let screen = if self.playing() {
            Screen::Player
        } else if self.app.authenticating() {
            Screen::Connecting
        } else if self.settings_open {
            Screen::Settings
        } else if !self.app.signed_in() && !self.app.settings.onboarding_completed() {
            Screen::Onboarding
        } else if !self.app.signed_in() {
            Screen::SignIn
        } else if !self.titles.is_empty() {
            Screen::Title
        } else if self.search.is_some() || self.app.can_filter() {
            Screen::Library
        } else {
            Screen::Home
        };
        if screen != self.screen {
            let previous = std::mem::replace(&mut self.screen, screen);
            self.entered(screen, previous);
        }
        if !self.app.message().is_empty() && !self.popups.iter().any(|popup| popup.dialog == Dialog::Message) {
            self.open_dialog(Dialog::Message);
        }
        if self.popups.is_empty() && !matches!(self.screen, Screen::Player | Screen::Connecting) {
            if self.pending_update_ready {
                self.pending_update_ready = false;
                self.open_dialog(Dialog::UpdateReady);
            } else if self.pending_update_dialog && self.update_offer.is_some() {
                self.pending_update_dialog = false;
                self.open_dialog(Dialog::Update);
            } else if self.pending_steam_prompt {
                self.pending_steam_prompt = false;
                self.open_dialog(Dialog::SteamPrompt);
            }
        }
        if let Some(popup) = self.popups.last() {
            let last = self.menu_items().len().saturating_sub(1);
            let index = popup.index.min(last);
            self.popups.last_mut().expect("checked above").index = index;
        }
        self.follow_shelf();
        // Content can shrink under the focus, as when a filter leaves fewer titles.
        let count = self.zone_len(self.focus);
        if count > 0 {
            self.focus.index = self.focus.index.min(count - 1);
        } else if self.focus.zone == Zone::Lead && self.screen == Screen::Title && !self.detail_ready() {
            // A reloading page brings the same buttons back.
        } else if self.focus.zone != Zone::None {
            self.focus = self.fallback_focus();
        }
        if self.screen == Screen::Home {
            self.remember_home();
        }
    }

    fn entered(&mut self, screen: Screen, previous: Screen) {
        self.popups.retain(|popup| popup.dialog == Dialog::Message);
        match screen {
            Screen::Player => {
                self.player.open(self.now);
                self.focus = Focus::NONE;
                return;
            }
            Screen::Connecting => self.focus = Focus::NONE,
            Screen::Onboarding => {
                self.onboarding_step = 0;
                self.focus = Focus::new(Zone::Onboarding, 0, 0);
            }
            Screen::SignIn => {
                self.titles.clear();
                self.search = None;
                self.home_shelf.clear();
                self.home_index.clear();
                self.awaiting_content = true;
                self.focus = Focus::new(Zone::Form, 0, 0);
            }
            Screen::Settings => self.focus = Focus::new(Zone::Settings, 0, 0),
            Screen::Title => {
                let page = self.titles.last().expect("the title screen has a page");
                self.focus = if page.unfocused { Focus::new(Zone::Lead, 0, 0) } else { page.focus };
            }
            Screen::Home | Screen::Library => self.focus_content(),
        }
        if previous == Screen::Settings
            && let Some(focus) = self.settings_return.take()
        {
            self.focus = focus;
        } else if self.focus.zone == Zone::Top && self.app.busy() {
            // The page is reloading, as after the last episode ends.
            self.awaiting_content = true;
        }
    }

    // Home and library focus

    /// Shelves that can be shown, by their position in the controller.
    pub fn home_rows(&self) -> Vec<(usize, &Shelf)> {
        self.app.shelves().iter().enumerate().filter(|(_, shelf)| shelf.loading || !shelf.items.is_empty()).collect()
    }

    /// The focused position within a home row, remembered by shelf title.
    pub fn home_position(&self, title: &str) -> usize {
        self.home_index.get(title).copied().unwrap_or(0)
    }

    /// The title described at the top of Home.
    pub fn featured(&self) -> Option<Rc<Item>> {
        let rows = self.home_rows();
        let row = rows
            .iter()
            .find(|(_, shelf)| shelf.title == self.home_shelf && !shelf.items.is_empty())
            .or_else(|| rows.iter().find(|(_, shelf)| !shelf.items.is_empty()))?;
        let index = self.home_position(&row.1.title).min(row.1.items.len() - 1);
        Some(row.1.items[index].clone())
    }

    fn remember_home(&mut self) {
        if self.focus.zone != Zone::Row {
            return;
        }
        if let Some(title) = self.home_rows().get(self.focus.row).map(|(_, shelf)| shelf.title.clone()) {
            self.home_index.insert(title.clone(), self.focus.index);
            self.home_shelf = title;
        }
    }

    /// Keeps the focus on its shelf when shelves above it come or go.
    fn follow_shelf(&mut self) {
        if self.screen != Screen::Home || self.focus.zone != Zone::Row {
            return;
        }
        let rows = self.home_rows();
        // Shelves of different libraries can share a title.
        if rows.get(self.focus.row).is_some_and(|(_, shelf)| shelf.title == self.home_shelf) {
            return;
        }
        if let Some(row) = rows.iter().position(|(_, shelf)| shelf.title == self.home_shelf) {
            self.focus.row = row;
        }
    }

    /// The home row that is in view.
    pub fn home_row(&self) -> usize {
        if self.focus.zone == Zone::Row {
            return self.focus.row;
        }
        self.home_rows().iter().position(|(_, shelf)| shelf.title == self.home_shelf).unwrap_or(0)
    }

    pub fn grid(&self) -> &[Rc<Item>] {
        self.app.shelves().first().map_or(&[], |shelf| &shelf.items)
    }
    /// The grid position in view.
    pub fn grid_position(&self) -> usize {
        if self.focus.zone == Zone::Grid { self.focus.index } else { self.library_focus.index }
    }
    pub fn columns(&self) -> usize {
        // The alphabet index takes the right edge.
        (((self.size.0 - MARGIN - 84.0 + 20.0) / GRID_PITCH) as usize).max(2)
    }
    pub fn has_letters(&self) -> bool {
        self.search.is_none()
            && self.app.sort() == SORTS[0]
            && (self.app.total() > LETTERS_FROM
                || self.app.letter().is_some()
                // Clearing the letter reloads the page; stay until it is known to be short.
                || (self.app.busy() && self.focus.zone == Zone::Letters))
    }

    fn focus_content(&mut self) {
        self.focus = self.fallback_focus();
        if self.screen == Screen::Library && self.library_focus.index < self.grid().len() {
            self.focus = self.library_focus;
        }
    }

    /// The first sensible place on the current screen.
    fn fallback_focus(&self) -> Focus {
        match self.screen {
            Screen::Home => {
                let rows = self.home_rows();
                let ready = |row: &usize| !rows[*row].1.items.is_empty();
                let row = (0..rows.len())
                    .find(|row| rows[*row].1.title == self.home_shelf && ready(row))
                    .or_else(|| (0..rows.len()).find(ready));
                match row {
                    Some(row) => {
                        let index = self.home_position(&rows[row].1.title).min(rows[row].1.items.len() - 1);
                        Focus::new(Zone::Row, row, index)
                    }
                    None => self.current_tab(),
                }
            }
            Screen::Library if self.search.is_some() => Focus::new(Zone::Tools, 0, 0),
            Screen::Library if !self.grid().is_empty() => Focus::new(Zone::Grid, 0, 0),
            Screen::Library if self.app.busy() => self.current_tab(),
            Screen::Library => Focus::new(Zone::Tools, 0, 0),
            Screen::Title => Focus::new(Zone::Lead, 0, 0),
            Screen::Onboarding => Focus::new(Zone::Onboarding, 0, 0),
            Screen::SignIn => Focus::new(Zone::Form, 0, 0),
            Screen::Settings => Focus::new(Zone::Settings, 0, 0),
            Screen::Connecting | Screen::Player => Focus::NONE,
        }
    }

    fn content_ready(&mut self) {
        self.settle();
        if std::mem::take(&mut self.awaiting_content) && matches!(self.screen, Screen::Home | Screen::Library) {
            self.library_focus = Focus::new(Zone::Grid, 0, 0);
            self.focus_content();
        }
        if self.screen == Screen::Home
            && self.steam_available
            && !self.steam_installed
            && !self.steam_prompted
            && !self.app.settings.steam_prompt_dismissed()
        {
            self.steam_prompted = true;
            self.pending_steam_prompt = true;
            self.settle();
        }
    }

    // Tabs

    /// Tab names: Home, then every library.
    pub fn tabs(&self) -> Vec<&str> {
        std::iter::once(self.tr().home)
            .chain(self.app.libraries().iter().map(|library| library.title.as_str()))
            .collect()
    }
    pub fn active_tab(&self) -> Option<usize> {
        if self.search.is_some() {
            return None;
        }
        let library = self.app.library();
        if library.is_empty() {
            return Some(0);
        }
        self.app.libraries().iter().position(|item| item.id == library).map(|index| index + 1)
    }
    fn current_tab(&self) -> Focus {
        Focus::new(Zone::Top, 0, self.active_tab().unwrap_or(0))
    }

    fn open_tab(&mut self, index: usize) {
        self.search = None;
        self.search_due = None;
        self.titles.clear();
        self.app.close_details();
        self.library_focus = Focus::new(Zone::Grid, 0, 0);
        self.awaiting_content = true;
        self.focus = Focus::new(Zone::Top, 0, index);
        match index.checked_sub(1).and_then(|index| self.app.libraries().get(index).cloned()) {
            Some(library) => self.app.open_library(&library),
            None => {
                self.home_shelf.clear();
                self.home_index.clear();
                self.app.home("Home");
            }
        }
    }

    // Input

    pub fn key(&mut self, key: Key, repeat: bool) {
        self.settle();
        let fullscreen = !self.app.settings.fullscreen();
        match key {
            Key::Fullscreen => self.set_fullscreen(fullscreen),
            _ if !self.popups.is_empty() => self.popup_key(key),
            _ if self.screen == Screen::Player => self.player_key(key, repeat),
            _ => self.browse_key(key),
        }
        self.settle();
    }

    /// A button or key goes down. On a title, the select button acts when it is let go.
    pub fn press(&mut self, key: Key, repeat: bool) {
        if key == Key::Accept {
            self.settle();
            let item = self.item_with_menu();
            if repeat && (self.hold != Hold::None || item.is_some()) {
                return;
            }
            self.hold = Hold::None;
            if let Some(item) = item {
                self.hold = Hold::Waiting { since: self.now, focus: self.focus, item: item.id.clone() };
                return;
            }
        } else if self.hold != Hold::Opened {
            self.hold = Hold::None;
        }
        self.key(key, repeat);
    }

    /// The select button is let go.
    pub fn release(&mut self) {
        let item = self.held_item();
        self.hold = Hold::None;
        if item.is_some() {
            self.key(Key::Accept, false);
        }
    }

    pub fn cancel_hold(&mut self) {
        self.hold = Hold::None;
    }

    /// The title the select button went down on, if it is still under the focus.
    fn held_item(&self) -> Option<Rc<Item>> {
        let Hold::Waiting { focus, item: id, .. } = &self.hold else { return None };
        self.item_with_menu().filter(|item| self.focus == *focus && item.id == *id)
    }

    /// A pointer held on a title, or its second button.
    pub fn hold(&mut self, zone: Zone, row: usize, index: usize) {
        self.settle();
        let target = Focus::new(zone, row, index);
        if self.popups.is_empty() && self.screen != Screen::Player && index < self.zone_len(target) {
            self.focus = target;
            self.follow_focus();
            if let Some(item) = self.item_with_menu() {
                self.open_item_menu(item);
            }
        }
        self.settle();
    }

    fn browse_key(&mut self, key: Key) {
        if self.screen == Screen::Connecting && key != Key::Back {
            return;
        }
        match key {
            Key::Up => self.move_vertical(-1),
            Key::Down => self.move_vertical(1),
            Key::Left => self.move_horizontal(-1),
            Key::Right => self.move_horizontal(1),
            Key::Accept => self.accept(),
            Key::Back => self.back(),
            Key::Extra => {
                if let Some(item) = self.focused_item() {
                    self.open_title(&item);
                }
            }
            Key::Search => self.open_search(),
            Key::Settings => self.open_settings(),
            Key::PreviousTab => self.step_tab(-1),
            Key::NextTab => self.step_tab(1),
            Key::Keyboard if self.field().is_some() => self.effects.push(Effect::OpenKeyboard),
            Key::Keyboard | Key::Info | Key::Stats | Key::Fullscreen => {}
        }
    }

    fn step_tab(&mut self, delta: isize) {
        if self.app.signed_in()
            && matches!(self.screen, Screen::Home | Screen::Library | Screen::Title | Screen::Settings)
        {
            self.settings_open = false;
            self.settings_return = None;
            let count = self.tabs().len() as isize;
            let current = self.active_tab().unwrap_or(0) as isize;
            self.open_tab((current + delta).rem_euclid(count) as usize);
        }
    }

    pub fn open_search(&mut self) {
        if !self.app.signed_in() || matches!(self.screen, Screen::Player | Screen::Connecting) {
            return;
        }
        self.settings_open = false;
        self.settings_return = None;
        if !self.titles.is_empty() {
            self.titles.clear();
            self.app.close_details();
        }
        self.search = Some(String::new());
        self.awaiting_content = false;
        self.settle();
        self.focus = Focus::new(Zone::Tools, 0, 0);
        if self.gamepad {
            self.effects.push(Effect::OpenKeyboard);
        }
    }

    pub fn open_settings(&mut self) {
        if self.screen != Screen::Settings && self.screen != Screen::Connecting {
            self.settings_return = Some(self.focus);
            self.settings_open = true;
        }
    }

    /// The focused text field, if any.
    pub fn field(&self) -> Option<Field> {
        if !self.popups.is_empty() {
            return None;
        }
        match (self.focus.zone, self.focus.index) {
            (Zone::Form, 0) => Some(Field::Server),
            (Zone::Form, 1) => Some(Field::Username),
            (Zone::Form, 2) => Some(Field::Password),
            (Zone::Tools, 0) if self.search.is_some() => Some(Field::Search),
            _ => None,
        }
    }

    pub fn edited(&mut self, field: Field, text: &str) {
        match field {
            Field::Search => {
                if self.search.as_deref() != Some(text) {
                    self.search = Some(text.to_string());
                    self.search_due = Some(self.now + SEARCH_DELAY);
                }
            }
            _ => self.fields[field as usize] = text.to_string(),
        }
    }

    fn run_search(&mut self) {
        self.search_due = None;
        if let Some(query) = self.search.clone().filter(|query| !query.trim().is_empty()) {
            self.library_focus = Focus::new(Zone::Grid, 0, 0);
            self.app.search(&query);
        }
    }

    /// Whether the grid shows results for what was typed.
    pub fn has_results(&self) -> bool {
        self.search.is_none() || self.app.searching()
    }

    /// A pointer press on something focusable.
    pub fn click(&mut self, zone: Zone, row: usize, index: usize) {
        self.settle();
        let target = Focus::new(zone, row, index);
        if zone == Zone::Menu {
            // The menu can have changed since it was drawn.
            if index < self.menu_items().len()
                && let Some(popup) = self.popups.last_mut()
            {
                popup.index = index;
                self.popup_key(Key::Accept);
            }
        } else if self.popups.is_empty() && index < self.zone_len(target) {
            self.focus = target;
            if self.screen == Screen::Player {
                self.player_key(Key::Accept, false);
            } else {
                self.follow_focus();
                if self.field().is_none() {
                    self.accept();
                }
            }
        }
        self.settle();
    }

    /// A pointer press outside every control.
    pub fn click_away(&mut self) {
        if !self.popups.is_empty() {
            self.popup_key(Key::Back);
        } else if self.screen == Screen::Player && !self.app.playback_pending() && !self.credits_screen() {
            self.player_activity();
            self.app.player.toggle_pause();
        }
        self.settle();
    }

    // Moving around

    /// How many things can be focused in a zone. 0 means the zone is not shown.
    pub fn zone_len(&self, focus: Focus) -> usize {
        match focus.zone {
            Zone::None | Zone::Menu => 0,
            // Search, settings, and profile follow the tabs.
            Zone::Top if !self.app.signed_in() || self.screen == Screen::Player => 0,
            Zone::Top => self.tabs().len() + 3,
            Zone::Lead if self.screen == Screen::Home => self.featured_actions().len(),
            Zone::Lead => self.title_actions().len(),
            Zone::Row if self.screen == Screen::Home => {
                self.home_rows().get(focus.row).map_or(0, |row| row.1.items.len())
            }
            Zone::Row => self.title_rows().get(focus.row).map_or(0, |&row| self.title_row_len(row)),
            Zone::Tools if self.search.is_some() => 1,
            Zone::Tools if self.screen == Screen::Library => FILTERS.len() + 1,
            Zone::Tools => 0,
            Zone::Grid if self.screen == Screen::Library && self.has_results() => self.grid().len(),
            Zone::Grid => 0,
            Zone::Letters if self.screen == Screen::Library && self.has_letters() => LETTERS.len(),
            Zone::Letters => 0,
            Zone::Onboarding if self.screen == Screen::Onboarding => self.onboarding_items().len(),
            Zone::Onboarding => 0,
            Zone::Form if self.screen == Screen::SignIn => 6,
            Zone::Form => 0,
            Zone::Settings if self.screen == Screen::Settings => self.settings().len(),
            Zone::Settings => 0,
            Zone::Prompt => match self.prompt() {
                Some(Prompt::Skip(_)) => 1,
                Some(Prompt::Next) => NEXT_ANSWERS.len(),
                None => 0,
            },
            Zone::Seek => usize::from(self.seekable()),
            Zone::Controls if self.screen == Screen::Player => self.controls().len(),
            Zone::Controls => 0,
        }
    }

    /// The zones of the current screen from top to bottom.
    fn column(&self) -> Vec<(Zone, usize)> {
        let mut zones = vec![(Zone::Top, 0)];
        match self.screen {
            Screen::Home => {
                zones.push((Zone::Lead, 0));
                zones.extend((0..self.home_rows().len()).map(|row| (Zone::Row, row)));
            }
            Screen::Title => {
                zones.push((Zone::Lead, 0));
                zones.extend((0..self.title_rows().len()).map(|row| (Zone::Row, row)));
            }
            Screen::Library => zones.extend([(Zone::Tools, 0), (Zone::Grid, 0)]),
            _ => {}
        }
        zones.retain(|&(zone, row)| self.zone_len(Focus::new(zone, row, 0)) > 0);
        zones
    }

    fn move_vertical(&mut self, delta: isize) {
        self.awaiting_content = false;
        let index = self.focus.index;
        match self.focus.zone {
            // Vertical lists.
            Zone::Form | Zone::Settings | Zone::Onboarding => {
                let last = self.zone_len(self.focus) - 1;
                match index.checked_add_signed(delta) {
                    Some(next) if next <= last => self.focus.index = next,
                    None if self.screen == Screen::Settings && self.app.signed_in() => self.focus = self.current_tab(),
                    _ => {}
                }
                return;
            }
            Zone::Letters => {
                self.focus.index = index.saturating_add_signed(delta).min(LETTERS.len() - 1);
                return;
            }
            Zone::Top if self.screen == Screen::Settings => {
                if delta > 0 {
                    self.focus = Focus::new(Zone::Settings, 0, 0);
                }
                return;
            }
            Zone::Grid => {
                let (columns, count) = (self.columns(), self.grid().len());
                if delta > 0 {
                    // The last row may be shorter than the column below the focus.
                    if index / columns < (count - 1) / columns {
                        self.focus.index = (index + columns).min(count - 1);
                    }
                    self.follow_focus();
                    return;
                }
                if index >= columns {
                    self.focus.index -= columns;
                    self.follow_focus();
                    return;
                }
            }
            _ => {}
        }
        if self.focus.zone == Zone::Tools && delta > 0 && self.grid().is_empty() && self.has_letters() {
            self.focus = self.letters();
            return;
        }
        let column = self.column();
        let here = column.iter().position(|&(zone, row)| (zone, row) == (self.focus.zone, self.focus.row));
        // Coming from somewhere no longer shown, start at the top.
        let next = here.map_or(Some(0), |here| here.checked_add_signed(delta));
        if let Some(&(zone, row)) = next.and_then(|next| column.get(next)) {
            self.focus = self.enter_zone(zone, row);
            self.follow_focus();
        }
    }

    /// Where focus lands when arriving in a zone from above or below.
    fn enter_zone(&self, zone: Zone, row: usize) -> Focus {
        let index = match zone {
            Zone::Top => return self.current_tab(),
            Zone::Row if self.screen == Screen::Home => {
                self.home_rows().get(row).map_or(0, |(_, shelf)| self.home_position(&shelf.title))
            }
            Zone::Row => match self.title_rows().get(row) {
                Some(TitleRow::Seasons) => self.titles.last().map_or(0, |page| page.season),
                Some(TitleRow::Episodes) => self.episode_position(),
                _ => 0,
            },
            Zone::Tools if self.search.is_none() => FILTERS.iter().position(|&f| f == self.app.filter()).unwrap_or(0),
            _ => 0,
        };
        let target = Focus::new(zone, row, index);
        Focus { index: index.min(self.zone_len(target).saturating_sub(1)), ..target }
    }

    fn move_horizontal(&mut self, delta: isize) {
        self.awaiting_content = false;
        let count = self.zone_len(self.focus);
        match self.focus.zone {
            Zone::Settings => return self.adjust_setting(delta),
            Zone::Onboarding => return self.adjust_onboarding(delta),
            Zone::Form | Zone::None => return,
            Zone::Letters => {
                if delta < 0 {
                    self.focus = if self.grid().is_empty() { self.fallback_focus() } else { self.library_focus };
                }
                return;
            }
            Zone::Grid => {
                let columns = self.columns();
                let at_edge = (self.focus.index + 1).is_multiple_of(columns) || self.focus.index + 1 == count;
                if delta > 0 && at_edge {
                    if self.has_letters() {
                        self.focus = self.letters();
                    }
                    return;
                }
                if delta < 0 && self.focus.index.is_multiple_of(columns) {
                    return;
                }
            }
            // The way back to the alphabet when a letter has no titles.
            Zone::Tools if delta > 0 && self.focus.index + 1 == count && self.has_letters() => {
                self.focus = self.letters();
                return;
            }
            _ => {}
        }
        if let Some(next) = self.focus.index.checked_add_signed(delta).filter(|&next| next < count) {
            self.focus.index = next;
            self.follow_focus();
        }
    }

    /// The alphabet, at the letter shown or that of the title in view.
    fn letters(&self) -> Focus {
        let letter = self.app.letter().or_else(|| initial(self.grid().get(self.grid_position())?));
        Focus::new(Zone::Letters, 0, letter.and_then(|letter| LETTERS.find(letter)).unwrap_or(0))
    }

    /// Applies what follows from focus itself, such as showing the focused season.
    fn follow_focus(&mut self) {
        let focus = self.focus;
        match self.screen {
            Screen::Home => self.remember_home(),
            Screen::Library if focus.zone == Zone::Grid => {
                self.library_focus = focus;
                // Fetch the next page before its first row comes into view.
                if focus.index + 3 * self.columns() >= self.grid().len() {
                    self.app.load_more();
                }
            }
            Screen::Title if focus.zone == Zone::Row => {
                let row = self.title_rows().get(focus.row).copied();
                let Some(page) = self.titles.last_mut() else { return };
                match row {
                    Some(TitleRow::Seasons) => page.season = focus.index,
                    Some(TitleRow::Episodes) => {
                        page.episodes.insert(page.season, focus.index);
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        if self.screen == Screen::Title
            && let Some(page) = self.titles.last_mut()
        {
            page.focus = focus;
            page.unfocused = false;
        }
    }

    fn back(&mut self) {
        match self.screen {
            Screen::Settings => self.settings_open = false,
            Screen::Title => {
                self.titles.pop();
                match self.titles.last() {
                    Some(page) => {
                        let item = page.item.clone();
                        self.focus = page.focus;
                        self.app.show_details(&item);
                    }
                    None => self.app.close_details(),
                }
            }
            Screen::Library if self.search.is_some() => {
                self.search = None;
                self.search_due = None;
                // Results replaced the page that was open before.
                if self.app.searching() {
                    self.open_tab(0);
                } else {
                    self.settle();
                    self.focus_content();
                }
            }
            Screen::Library => {
                self.awaiting_content = true;
                self.library_focus = Focus::new(Zone::Grid, 0, 0);
                self.app.back();
            }
            Screen::Onboarding if self.onboarding_step > 0 => {
                self.onboarding_step -= 1;
                self.focus = Focus::new(Zone::Onboarding, 0, 0);
            }
            Screen::Onboarding | Screen::Home | Screen::SignIn => self.open_dialog(Dialog::Exit),
            Screen::Connecting => self.effects.push(Effect::Quit),
            Screen::Player => {}
        }
    }

    fn accept(&mut self) {
        let Focus { zone, row, index } = self.focus;
        match zone {
            Zone::Top => match index.checked_sub(self.tabs().len()) {
                None => {
                    self.settings_open = false;
                    self.settings_return = None;
                    self.open_tab(index);
                }
                Some(0) => self.open_search(),
                Some(_) => self.open_settings(),
            },
            Zone::Lead if self.screen == Screen::Home => {
                let action = self.featured_actions().get(index).copied();
                if let (Some(action), Some(item)) = (action, self.featured()) {
                    match action {
                        Action::Play => self.app.play(&item, true, PlayOptions::default()),
                        _ => self.open_title(&item),
                    }
                }
            }
            Zone::Lead => self.title_action(index),
            Zone::Row if self.screen == Screen::Title => self.title_row_action(row, index),
            Zone::Row | Zone::Grid => {
                if let Some(item) = self.focused_item() {
                    self.open_item(&item);
                }
            }
            Zone::Tools if self.search.is_some() => self.accept_field(Field::Search),
            Zone::Tools if index < FILTERS.len() => self.app.set_filter(FILTERS[index]),
            Zone::Tools => self.open_dialog(Dialog::Sort),
            Zone::Letters => {
                let letter = LETTERS.chars().nth(index);
                // Choosing the same letter again shows everything.
                self.app.set_letter(letter.filter(|_| letter != self.app.letter()));
                self.library_focus = Focus::new(Zone::Grid, 0, 0);
            }
            Zone::Form => self.accept_form(index),
            Zone::Onboarding => self.accept_onboarding(index),
            Zone::Settings => self.accept_setting(index),
            _ => {}
        }
    }

    fn accept_field(&mut self, field: Field) {
        if self.gamepad {
            return self.effects.push(Effect::OpenKeyboard);
        }
        self.submit(field);
    }

    /// Enter pressed in a text field, on a keyboard or Steam's on-screen one.
    pub fn submit(&mut self, field: Field) {
        match field {
            Field::Search => {
                self.run_search();
                self.awaiting_content = true;
            }
            _ => self.focus = Focus::new(Zone::Form, 0, field as usize + 1),
        }
    }

    fn accept_form(&mut self, index: usize) {
        match index {
            0 => self.accept_field(Field::Server),
            1 => self.accept_field(Field::Username),
            2 => self.accept_field(Field::Password),
            3 => self.remember = !self.remember,
            4 => {
                let [server, username, password] = &self.fields;
                self.app.login(server, username, password, self.remember);
                self.fields[Field::Password as usize].clear();
            }
            _ => self.open_settings(),
        }
    }

    // Titles

    /// The title under the focus, on any screen that lists titles.
    pub fn focused_item(&self) -> Option<Rc<Item>> {
        let Focus { zone, row, index } = self.focus;
        match (self.screen, zone) {
            (Screen::Home, Zone::Row) => self.home_rows().get(row)?.1.items.get(index).cloned(),
            (Screen::Library, Zone::Grid) => self.grid().get(index).cloned(),
            (Screen::Title, Zone::Row) => match self.title_rows().get(row)? {
                TitleRow::Episodes => self.season()?.items.get(index).cloned(),
                TitleRow::Following => self.app.detail()?.next_episode.clone(),
                _ => None,
            },
            _ => None,
        }
    }

    /// The focused title, if holding the select button opens a menu for it.
    pub fn item_with_menu(&self) -> Option<Rc<Item>> {
        let folder = |item: &Item| matches!(item.kind.as_str(), "CollectionFolder" | "Folder");
        self.focused_item().filter(|item| self.popups.is_empty() && !folder(item))
    }

    fn open_item_menu(&mut self, item: Rc<Item>) {
        self.menu_item = Some(item);
        self.open_dialog(Dialog::Item);
    }

    /// The choices in the menu of a title.
    pub fn item_actions(&self) -> Vec<Action> {
        let Some(item) = &self.menu_item else { return Vec::new() };
        let mut actions = Vec::new();
        if item.playable {
            actions.push(Action::Play);
            if item.progress > 0.0 {
                actions.push(Action::Restart);
            }
        }
        actions.extend([Action::Details, Action::Favorite, Action::Watched]);
        let here = self.titles.last().is_some_and(|page| page.item.id == item.series_id);
        if item.is_episode() && !item.series_id.is_empty() && !here {
            actions.push(Action::Series);
        }
        actions
    }

    fn item_action(&mut self, action: Action) {
        let Some(item) = self.menu_item.take() else { return };
        match action {
            Action::Play | Action::Restart if self.screen == Screen::Title => self.play(&item, action == Action::Play),
            Action::Play | Action::Restart => {
                self.app.play(&item, action == Action::Play, PlayOptions::default());
            }
            Action::Details => self.open_title(&item),
            Action::Favorite => self.app.set_favorite(&item.id, !item.favorite),
            Action::Watched => self.app.set_played(&item.id, !item.played),
            Action::Series => self.open_title(&Item::series(&item.series_id, &item.series_name)),
            Action::Episodes | Action::Browse | Action::Options => {}
        }
    }

    fn open_item(&mut self, item: &Item) {
        match item.kind.as_str() {
            "CollectionFolder" | "Folder" => {
                self.awaiting_content = true;
                self.app.open(item);
            }
            _ => self.open_title(item),
        }
    }

    pub fn open_title(&mut self, item: &Item) {
        if let Some(page) = self.titles.last_mut() {
            page.focus = self.focus;
        }
        let mut page = if item.kind == "Season" && !item.series_id.is_empty() {
            TitlePage::new(Item::series(&item.series_id, &item.series_name))
        } else {
            TitlePage::new(item.clone())
        };
        if item.kind == "Season" {
            page.wanted_season = item.id.clone();
        }
        self.app.show_details(&page.item);
        self.focus = page.focus;
        self.titles.push(page);
    }

    /// Follows the controller's detail state.
    fn title_changed(&mut self) {
        let (Some(detail), Some(page)) = (self.app.detail(), self.titles.last_mut()) else { return };
        if detail.item.id != page.item.id {
            return;
        }
        page.item = detail.item.clone();
        let saved = page.focus;
        // Everything has loaded: choose the season to show.
        if detail.seasons.is_empty() || detail.seasons_loading {
        } else if !page.wanted_season.is_empty() {
            let wanted = std::mem::take(&mut page.wanted_season);
            page.season = detail.seasons.iter().position(|season| season.id == wanted).unwrap_or(0);
        } else if page.unfocused {
            page.season = next_up(&detail.seasons).map_or(0, |(season, _)| season);
        }
        // Rows disappear while a page reloads. Return to the one that was focused.
        if self.screen == Screen::Title
            && self.focus.zone == Zone::Lead
            && saved.zone == Zone::Row
            && self.zone_len(saved) > saved.index
        {
            self.focus = saved;
        }
    }

    fn detail_ready(&self) -> bool {
        self.app.detail().is_some_and(|detail| !detail.loading)
    }

    /// The shelf of episodes for the chosen season.
    pub fn season(&self) -> Option<&Shelf> {
        self.app.detail()?.seasons.get(self.titles.last()?.season)
    }

    /// Where the episode row starts: the last place visited, or the next episode to watch.
    pub fn episode_position(&self) -> usize {
        let Some(page) = self.titles.last() else { return 0 };
        page.episodes.get(&page.season).copied().unwrap_or_else(|| {
            let seasons = self.app.detail().map_or(&[][..], |detail| &detail.seasons);
            match next_up(seasons) {
                Some((season, episode)) if season == page.season => episode,
                _ => 0,
            }
        })
    }

    /// What Play starts: the title itself, or a series' next episode.
    pub fn play_target(&self) -> Option<Rc<Item>> {
        let detail = self.app.detail().filter(|detail| !detail.loading)?;
        if detail.item.playable {
            return Some(detail.item.clone());
        }
        if detail.seasons_loading {
            return None;
        }
        let (season, episode) = next_up(&detail.seasons)?;
        Some(detail.seasons[season].items[episode].clone())
    }

    pub fn featured_actions(&self) -> Vec<Action> {
        // Too little room above the shelves for buttons.
        if self.shelf_top() < 300.0 {
            return Vec::new();
        }
        match self.featured() {
            Some(item) if item.playable => vec![Action::Play, Action::Details],
            Some(_) => vec![Action::Details],
            None => Vec::new(),
        }
    }

    /// Where the shelves start on Home. The focused shelf always fits below.
    pub fn shelf_top(&self) -> f32 {
        (self.size.1 - 390.0).max(110.0)
    }

    pub fn title_actions(&self) -> Vec<Action> {
        if !self.detail_ready() {
            return Vec::new();
        }
        let Some(detail) = self.app.detail() else { return Vec::new() };
        let item = &detail.item;
        let mut actions = Vec::new();
        match self.play_target() {
            Some(target) => {
                actions.push(Action::Play);
                if target.progress > 0.0 {
                    actions.push(Action::Restart);
                }
            }
            None if item.is_series() && detail.seasons_loading => actions.push(Action::Episodes),
            None if item.folder && !item.is_series() => actions.push(Action::Browse),
            None => {}
        }
        actions.extend([Action::Favorite, Action::Watched]);
        if item.playable {
            actions.push(Action::Options);
        }
        if item.is_episode() && !item.series_id.is_empty() {
            actions.push(Action::Series);
        }
        actions
    }

    pub fn title_rows(&self) -> Vec<TitleRow> {
        let Some(detail) = self.app.detail().filter(|detail| !detail.loading) else { return Vec::new() };
        let mut rows = Vec::new();
        if !detail.seasons.is_empty() {
            rows.extend([TitleRow::Seasons, TitleRow::Episodes]);
        }
        if detail.next_episode.is_some() {
            rows.push(TitleRow::Following);
        }
        if detail.item.playable && !detail.item.chapters.is_empty() {
            rows.push(TitleRow::Chapters);
        }
        if !detail.item.people.is_empty() {
            rows.push(TitleRow::Cast);
        }
        rows
    }

    fn title_row_len(&self, row: TitleRow) -> usize {
        let Some(detail) = self.app.detail() else { return 0 };
        match row {
            TitleRow::Seasons => detail.seasons.len(),
            TitleRow::Episodes => self.season().map_or(0, |season| season.items.len()),
            TitleRow::Following => 1,
            TitleRow::Chapters => detail.item.chapters.len(),
            TitleRow::Cast => detail.item.people.len(),
        }
    }

    fn title_action(&mut self, index: usize) {
        let Some(action) = self.title_actions().get(index).copied() else { return };
        let Some(item) = self.app.detail().map(|detail| detail.item.clone()) else { return };
        match action {
            Action::Play | Action::Restart => {
                if let Some(target) = self.play_target() {
                    self.play(&target, action == Action::Play);
                }
            }
            Action::Browse => {
                self.titles.clear();
                self.app.close_details();
                self.awaiting_content = true;
                self.app.open(&item);
            }
            Action::Favorite => self.app.set_favorite(&item.id, !item.favorite),
            Action::Watched => self.app.set_played(&item.id, !item.played),
            Action::Options => self.open_dialog(Dialog::Options),
            Action::Series => self.open_title(&Item::series(&item.series_id, &item.series_name)),
            Action::Episodes | Action::Details => {}
        }
    }

    fn title_row_action(&mut self, row: usize, index: usize) {
        let Some(row) = self.title_rows().get(row).copied() else { return };
        match row {
            TitleRow::Episodes => {
                if let Some(episode) = self.focused_item() {
                    self.play(&episode, true);
                }
            }
            TitleRow::Following => {
                if let Some(episode) = self.focused_item() {
                    self.open_title(&episode);
                }
            }
            TitleRow::Chapters => {
                let Some(item) = self.app.detail().map(|detail| detail.item.clone()) else { return };
                let mut item = Item::clone(&item);
                item.set_position(item.chapters[index].ticks);
                self.play(&item, true);
            }
            TitleRow::Seasons | TitleRow::Cast => {}
        }
    }

    fn play(&mut self, item: &Item, resume: bool) {
        self.follow_focus();
        let Some(page) = self.titles.last() else { return };
        // Choices belong to the title they were made for.
        let options = if page.item.id == item.id { page.options.clone() } else { PlayOptions::default() };
        self.app.play(item, resume, options);
    }

    // Settings

    pub fn settings(&self) -> Vec<Setting> {
        use Setting::*;
        let mut settings = vec![
            Scale,
            Language,
            Fullscreen,
            Mode,
            Limit,
            Hardware,
            SmartTracks,
            Themes,
            Volume,
            AutoUpdate,
            CheckUpdates,
        ];
        if self.steam_available {
            settings.push(Steam);
        }
        if self.app.signed_in() {
            settings.extend([Account, SignOut]);
        }
        settings.push(Exit);
        settings
    }

    pub fn setting_item(&self, setting: Setting) -> MenuItem {
        let s = &self.app.settings;
        let lang = self.language();
        let tr = self.tr();
        let toggle = |label: &str, detail: &str, on: bool| MenuItem {
            label: label.into(),
            detail: detail.into(),
            kind: MenuKind::Toggle,
            value: if on { tr.on } else { tr.off }.into(),
            checked: on,
            enabled: true,
            ..MenuItem::default()
        };
        let choice = |label: &str, detail: &str, value: String, first: bool, last: bool| MenuItem {
            label: label.into(),
            detail: detail.into(),
            kind: MenuKind::Choice,
            value: value.into(),
            first,
            last,
            enabled: true,
            ..MenuItem::default()
        };
        let action = |label: &str, detail: &str| action_item(label, detail);
        match setting {
            Setting::Scale => {
                let percent = (s.ui_scale() * 100.0).round() as i64;
                choice(tr.interface_scale, "", format!("{percent}%"), percent <= 75, percent >= 150)
            }
            Setting::Language => {
                let code = s.language();
                choice(
                    tr.language,
                    tr.language_detail,
                    i18n::language_label(code, lang),
                    code == LANGUAGE_CODES[0],
                    code == LANGUAGE_CODES[LANGUAGE_CODES.len() - 1],
                )
            }
            Setting::Fullscreen => toggle(tr.fullscreen, "", s.fullscreen()),
            Setting::Mode => {
                let (value, detail) = match s.playback_mode() {
                    "direct" => (tr.mode_direct, tr.mode_direct_detail),
                    "transcode" => (tr.mode_transcode, tr.mode_transcode_detail),
                    _ => (tr.mode_auto, tr.mode_auto_detail),
                };
                choice(
                    tr.playback_mode,
                    detail,
                    value.into(),
                    s.playback_mode() == "auto",
                    s.playback_mode() == "transcode",
                )
            }
            Setting::Limit => {
                let bitrate = s.bitrate();
                let value = format!("{} Mbps", bitrate / 1_000_000);
                let (first, last) = (bitrate <= BITRATES[0], bitrate >= BITRATES[BITRATES.len() - 1]);
                choice(tr.streaming_limit, tr.streaming_limit_detail, value, first, last)
            }
            Setting::Hardware => toggle(tr.hardware_decoding, tr.hardware_decoding_detail, s.hardware_decoding()),
            Setting::SmartTracks => toggle(tr.smart_tracks, tr.smart_tracks_detail, s.smart_tracks()),
            Setting::Themes => toggle(tr.theme_songs, tr.theme_songs_detail, s.theme_songs()),
            Setting::Volume => MenuItem {
                label: tr.theme_volume.into(),
                kind: MenuKind::Slider,
                value: format!("{}%", s.theme_song_volume()).into(),
                fraction: s.theme_song_volume() as f32 / 100.0,
                enabled: s.theme_songs(),
                ..MenuItem::default()
            },
            Setting::AutoUpdate => toggle(tr.auto_update, tr.auto_update_detail, s.auto_update()),
            Setting::CheckUpdates => {
                let (label, detail) = match &self.update_progress {
                    UpdateProgress::Checking => {
                        (tr.checking_updates.into(), format!("{} {}", tr.current_version, env!("CARGO_PKG_VERSION")))
                    }
                    UpdateProgress::Downloading(version) => {
                        (format!("{} {version}…", tr.installing_prefix), tr.downloading_from_github.into())
                    }
                    UpdateProgress::Ready(version) => {
                        (format!("{} {version}", tr.restart_to_update), tr.update_downloaded.into())
                    }
                    UpdateProgress::Idle => match &self.update_offer {
                        Some(offer) => (
                            format!("{} {}", tr.update_to_prefix, offer.version),
                            format!("{} {}", tr.installed_version, env!("CARGO_PKG_VERSION")),
                        ),
                        None => (tr.check_updates.into(), format!("{} {}", tr.version_word, env!("CARGO_PKG_VERSION"))),
                    },
                };
                action(&label, &detail)
            }
            Setting::Steam => {
                let label = if self.steam_installing {
                    tr.adding_to_steam
                } else if self.steam_installed {
                    tr.update_steam_shortcut
                } else {
                    tr.add_to_steam
                };
                action(label, tr.steam_detail)
            }
            Setting::Account => MenuItem {
                label: self.app.username().into(),
                detail: format!("{} {}", tr.signed_in_to, s.get("server")).into(),
                kind: MenuKind::Text,
                enabled: true,
                ..MenuItem::default()
            },
            Setting::SignOut => action(tr.sign_out, ""),
            Setting::Exit => action(tr.exit_sofafin, ""),
        }
    }

    fn set_fullscreen(&mut self, on: bool) {
        self.app.settings.set_fullscreen(on);
        self.effects.push(Effect::SetFullscreen(on));
    }

    fn adjust_setting(&mut self, delta: isize) {
        let Some(setting) = self.settings().get(self.focus.index).copied() else { return };
        self.adjust_setting_kind(setting, delta);
    }

    fn adjust_setting_kind(&mut self, setting: Setting, delta: isize) {
        let settings = &mut self.app.settings;
        match setting {
            Setting::Scale => {
                let percent = (settings.ui_scale() * 20.0).round() as i64 + delta as i64;
                settings.set_ui_scale(percent as f64 / 20.0);
            }
            Setting::Language => {
                let current = LANGUAGE_CODES.iter().position(|&code| code == settings.language()).unwrap_or(0);
                let next = current.saturating_add_signed(delta).min(LANGUAGE_CODES.len() - 1);
                settings.set_language(LANGUAGE_CODES[next]);
            }
            Setting::Fullscreen => {
                let on = !settings.fullscreen();
                self.set_fullscreen(on);
            }
            Setting::Mode => {
                let current = PLAYBACK_MODES.iter().position(|&mode| mode == settings.playback_mode()).unwrap_or(0);
                let next = current.saturating_add_signed(delta).min(PLAYBACK_MODES.len() - 1);
                settings.set_playback_mode(PLAYBACK_MODES[next]);
            }
            Setting::Limit => {
                let bitrate = settings.bitrate();
                let next = if delta > 0 {
                    BITRATES.into_iter().find(|&rate| rate > bitrate)
                } else {
                    BITRATES.into_iter().rev().find(|&rate| rate < bitrate)
                };
                if let Some(next) = next {
                    settings.set_bitrate(next);
                }
            }
            Setting::Hardware => {
                let on = !settings.hardware_decoding();
                settings.set_hardware_decoding(on);
            }
            Setting::SmartTracks => {
                let on = !settings.smart_tracks();
                settings.set_smart_tracks(on);
            }
            Setting::Themes => {
                let on = !settings.theme_songs();
                settings.set_theme_songs(on);
            }
            Setting::Volume if settings.theme_songs() => {
                let volume = settings.theme_song_volume() + 5 * delta as i64;
                settings.set_theme_song_volume(volume);
            }
            Setting::AutoUpdate => {
                let on = !settings.auto_update();
                settings.set_auto_update(on);
            }
            _ => {}
        }
        self.app.settings_changed();
    }

    // Onboarding

    pub fn onboarding_items(&self) -> Vec<MenuItem> {
        let tr = self.tr();
        match self.onboarding_step {
            0 => vec![
                self.setting_item(Setting::Language),
                action_item(tr.onboarding_continue, ""),
                action_item(tr.onboarding_skip, ""),
            ],
            1 => vec![
                self.setting_item(Setting::Scale),
                self.setting_item(Setting::Mode),
                self.setting_item(Setting::SmartTracks),
                action_item(tr.onboarding_continue, ""),
                action_item(tr.back, ""),
            ],
            _ => vec![action_item(tr.onboarding_get_started, ""), action_item(tr.back, "")],
        }
    }

    fn onboarding_setting(&self, index: usize) -> Option<Setting> {
        match (self.onboarding_step, index) {
            (0, 0) => Some(Setting::Language),
            (1, 0) => Some(Setting::Scale),
            (1, 1) => Some(Setting::Mode),
            (1, 2) => Some(Setting::SmartTracks),
            _ => None,
        }
    }

    fn adjust_onboarding(&mut self, delta: isize) {
        if let Some(setting) = self.onboarding_setting(self.focus.index) {
            self.adjust_setting_kind(setting, delta);
        }
    }

    fn accept_onboarding(&mut self, index: usize) {
        if let Some(setting) = self.onboarding_setting(index) {
            if self.setting_item(setting).last {
                match setting {
                    Setting::Scale => self.app.settings.set_ui_scale(0.75),
                    Setting::Language => self.app.settings.set_language(LANGUAGE_CODES[0]),
                    Setting::Mode => self.app.settings.set_playback_mode(PLAYBACK_MODES[0]),
                    _ => {}
                }
                self.app.settings_changed();
            } else {
                self.adjust_setting_kind(setting, 1);
            }
            return;
        }
        match (self.onboarding_step, index) {
            (0, 1) => {
                self.onboarding_step = 1;
                self.focus = Focus::new(Zone::Onboarding, 0, 0);
            }
            (0, 2) | (2, 0) => {
                self.app.settings.set_onboarding_completed(true);
            }
            (1, 3) => {
                self.onboarding_step = 2;
                self.focus = Focus::new(Zone::Onboarding, 0, 0);
            }
            (1, 4) | (2, 1) => {
                self.onboarding_step = self.onboarding_step.saturating_sub(1);
                self.focus = Focus::new(Zone::Onboarding, 0, 0);
            }
            _ => {}
        }
    }

    /// A pointer on the theme volume slider.
    pub fn set_theme_volume(&mut self, fraction: f64) {
        let Some(index) = self.settings().iter().position(|&setting| setting == Setting::Volume) else { return };
        if self.screen != Screen::Settings || !self.popups.is_empty() {
            return;
        }
        self.focus = Focus::new(Zone::Settings, 0, index);
        let volume = (fraction.clamp(0.0, 1.0) * 20.0).round() as i64 * 5;
        if self.app.settings.theme_songs() && volume != self.app.settings.theme_song_volume() {
            self.app.settings.set_theme_song_volume(volume);
            self.app.settings_changed();
        }
    }

    fn accept_setting(&mut self, index: usize) {
        let Some(setting) = self.settings().get(index).copied() else { return };
        match setting {
            Setting::CheckUpdates => self.request_update_action(),
            Setting::Steam => self.request_steam_install(),
            Setting::SignOut => self.open_dialog(Dialog::SignOut),
            Setting::Exit => self.open_dialog(Dialog::Exit),
            Setting::Account | Setting::Volume => {}
            _ if self.setting_item(setting).last => {
                // Accept cycles, so every value is reachable with one button.
                match setting {
                    Setting::Scale => self.app.settings.set_ui_scale(0.75),
                    Setting::Language => self.app.settings.set_language(LANGUAGE_CODES[0]),
                    Setting::Mode => self.app.settings.set_playback_mode(PLAYBACK_MODES[0]),
                    _ => self.app.settings.set_bitrate(BITRATES[0]),
                }
                self.app.settings_changed();
            }
            _ => self.adjust_setting(1),
        }
    }

    // Menus and dialogs

    pub fn open_dialog(&mut self, dialog: Dialog) {
        self.popups.push(Popup { dialog, index: 0, scroll: 0.0 });
        let items = self.menu_items();
        // Start on the current choice. Dialogs list their safe answer first.
        let index = items.iter().position(|item| item.checked && item.kind == MenuKind::Option).unwrap_or(0);
        self.popups.last_mut().expect("just pushed").index = index;
    }

    /// Heading and body text of the open dialog.
    pub fn dialog_text(&self) -> (String, String) {
        let Some(dialog) = self.dialog() else { return Default::default() };
        let tr = self.tr();
        match dialog {
            Dialog::Message => (String::new(), self.app.message().to_string()),
            Dialog::Exit => (tr.exit_title.into(), String::new()),
            Dialog::SignOut => (format!("{} {}?", tr.sign_out_prefix, self.app.username()), String::new()),
            Dialog::Sort => (tr.sort_by.into(), String::new()),
            Dialog::Item => self.menu_item.as_ref().map(|item| format::playing(item)).unwrap_or_default(),
            Dialog::Options => {
                // The streams can be a long list, which has its own dialog.
                let info = self.option_source().and_then(|source| source.media_info.lines().next());
                (tr.playback_options.into(), info.unwrap_or_default().into())
            }
            Dialog::Quality => (tr.quality.into(), String::new()),
            Dialog::Audio => (tr.audio.into(), String::new()),
            Dialog::Subtitles => (tr.subtitles.into(), String::new()),
            Dialog::Info if self.screen != Screen::Player => {
                (tr.media_info.into(), self.option_source().map(|s| s.media_info.clone()).unwrap_or_default())
            }
            Dialog::Info => {
                let method = match self.app.play_method() {
                    Some(Method::DirectPlay) => tr.direct_play,
                    Some(Method::Transcode) => tr.transcoding,
                    None => "",
                };
                let info = self.app.current_source().media_info;
                let player = &self.app.player;
                let tracks =
                    format!("{}: {}\n{}: {}", tr.audio, player.audio_track(), tr.subtitles, player.subtitle_track());
                (tr.media_info.into(), format!("{method}\n{info}\n\n{tracks}"))
            }
            Dialog::Stop { .. } => (tr.stop_playing_title.into(), tr.stop_playing_body.into()),
            Dialog::Update => {
                let Some(offer) = &self.update_offer else { return Default::default() };
                let notes =
                    if offer.notes.is_empty() { tr.update_default_notes.to_string() } else { offer.notes.clone() };
                (
                    format!("Sofafin {} {}", offer.version, tr.update_available_suffix),
                    format!("{}: {}\n\n{notes}", tr.installed_version, env!("CARGO_PKG_VERSION")),
                )
            }
            Dialog::UpdateReady => {
                let version = match &self.update_progress {
                    UpdateProgress::Ready(version) => version.as_str(),
                    _ => "",
                };
                (format!("Sofafin {version} {}", tr.update_installed_suffix), tr.update_installed_body.into())
            }
            Dialog::SteamPrompt => (tr.steam_prompt_title.into(), tr.steam_prompt_body.into()),
        }
    }

    pub fn menu_items(&self) -> Vec<MenuItem> {
        let Some(dialog) = self.dialog() else { return Vec::new() };
        let lang = self.language();
        let tr = self.tr();
        let action = |label: &str| action_item(label, "");
        let option = |label: String, checked: bool| MenuItem {
            label: label.into(),
            kind: MenuKind::Option,
            checked,
            enabled: true,
            ..MenuItem::default()
        };
        match dialog {
            Dialog::Message | Dialog::Info => vec![action(tr.close)],
            Dialog::Exit => vec![action(tr.cancel), action(tr.exit)],
            Dialog::SignOut => vec![action(tr.cancel), action(tr.sign_out)],
            Dialog::Stop { mark_watched: true, .. } => {
                vec![action(tr.keep_playing), action(tr.stop_and_mark_watched), action(tr.stop)]
            }
            Dialog::Stop { mark_watched: false, .. } => vec![action(tr.keep_playing), action(tr.stop)],
            Dialog::Update => vec![action(tr.install_update), action(tr.later), action(tr.skip_version)],
            Dialog::UpdateReady => vec![action(tr.restart_now), action(tr.later)],
            Dialog::SteamPrompt => vec![action(tr.add_to_steam), action(tr.not_now), action(tr.dont_show_again)],
            Dialog::Sort => {
                SORTS.iter().map(|&sort| option(tr.sort_label(sort).into(), sort == self.app.sort())).collect()
            }
            Dialog::Item => {
                let Some(item) = &self.menu_item else { return Vec::new() };
                let label = |shown: &Action| match shown {
                    Action::Play if item.progress > 0.0 => tr.resume,
                    Action::Play => tr.play,
                    Action::Restart => tr.restart,
                    Action::Favorite if item.favorite => tr.remove_favorite,
                    Action::Favorite => tr.add_favorite,
                    Action::Watched if item.played => tr.mark_unwatched,
                    Action::Watched => tr.mark_watched,
                    Action::Series => tr.go_to_series,
                    _ => tr.more_info,
                };
                self.item_actions().iter().map(|shown| action(label(shown))).collect()
            }
            Dialog::Quality => {
                let current = self.app.options().quality;
                let mut items: Vec<MenuItem> = QUALITIES
                    .iter()
                    .map(|&value| option(format::quality_localized(value, lang), value == current))
                    .collect();
                items.push(MenuItem {
                    label: tr.stats_title.into(),
                    kind: MenuKind::Toggle,
                    value: if self.player.stats { tr.on } else { tr.off }.into(),
                    checked: self.player.stats,
                    enabled: true,
                    ..MenuItem::default()
                });
                items.push(action(tr.media_info));
                items
            }
            Dialog::Audio | Dialog::Subtitles => {
                let (choices, current) = self.live_tracks(dialog == Dialog::Subtitles);
                choices.into_iter().map(|(index, label)| option(label, index == current)).collect()
            }
            Dialog::Options => {
                let mut items: Vec<MenuItem> = self
                    .option_rows()
                    .iter()
                    .map(|row| MenuItem {
                        label: row.label.into(),
                        kind: MenuKind::Choice,
                        value: row.choices[row.current].1.as_str().into(),
                        first: row.current == 0,
                        last: row.current + 1 == row.choices.len(),
                        enabled: true,
                        ..MenuItem::default()
                    })
                    .collect();
                items.extend([action(tr.media_info), action(tr.done)]);
                items
            }
        }
    }

    fn live_tracks(&self, subtitles: bool) -> (Vec<(i64, String)>, i64) {
        let (player, options) = (&self.app.player, self.app.options());
        let playing = if subtitles { player.subtitle_track() } else { player.audio_track() };
        let choices = format::track_choices_localized(&self.app.current_source(), subtitles, playing, self.language());
        (choices, if subtitles { options.subtitle } else { options.audio })
    }

    fn option_source(&self) -> Option<&Source> {
        let page = self.titles.last()?;
        let sources = &page.item.sources;
        sources.iter().find(|source| source.id == page.options.source_id).or(sources.first())
    }

    fn option_rows(&self) -> Vec<OptionRow> {
        let Some(page) = self.titles.last() else { return Vec::new() };
        let lang = self.language();
        let tr = self.tr();
        let mut rows = Vec::new();
        let mut add = |field: OptionField, label: &'static str, choices: Vec<(i64, String)>, value: i64| {
            let current = choices.iter().position(|(choice, _)| *choice == value).unwrap_or(0);
            rows.push(OptionRow { field, label, choices, current });
        };
        let sources = &page.item.sources;
        if sources.len() > 1 {
            let names = sources.iter().enumerate().map(|(i, source)| (i as i64, source.name.clone())).collect();
            let current = sources.iter().position(|source| source.id == page.options.source_id).unwrap_or(0);
            add(OptionField::Version, tr.version_word, names, current as i64);
        }
        add(
            OptionField::Quality,
            tr.quality,
            QUALITIES.iter().map(|&value| (value, format::quality_localized(value, lang))).collect(),
            page.options.quality,
        );
        let fallback = Source::default();
        let source = self.option_source().unwrap_or(&fallback);
        add(OptionField::Audio, tr.audio, format::track_choices_localized(source, false, "", lang), page.options.audio);
        add(
            OptionField::Subtitles,
            tr.subtitles,
            format::track_choices_localized(source, true, "", lang),
            page.options.subtitle,
        );
        rows
    }

    fn adjust_option(&mut self, index: usize, delta: isize, wrap: bool) {
        let rows = self.option_rows();
        let Some(row) = rows.get(index) else { return };
        let count = row.choices.len() as isize;
        let next = row.current as isize + delta;
        let next = if wrap { next.rem_euclid(count) } else { next.clamp(0, count - 1) } as usize;
        let value = row.choices[next].0;
        let Some(page) = self.titles.last_mut() else { return };
        match row.field {
            OptionField::Version if next != row.current => {
                // Stream numbers differ between versions.
                page.options.source_id = page.item.sources[next].id.clone();
                page.options.audio = AUTOMATIC;
                page.options.subtitle = AUTOMATIC;
            }
            OptionField::Quality => page.options.quality = value,
            OptionField::Audio => page.options.audio = value,
            OptionField::Subtitles => page.options.subtitle = value,
            _ => {}
        }
    }

    fn popup_key(&mut self, key: Key) {
        let count = self.menu_items().len();
        let overflow = self.text_overflow.max(0.0);
        let Some(popup) = self.popups.last_mut() else { return };
        let (dialog, index) = (popup.dialog, popup.index);
        match key {
            // With a single answer, the arrows scroll the text.
            Key::Up if count == 1 => popup.scroll = (popup.scroll.min(overflow) - TEXT_STEP).max(0.0),
            Key::Down if count == 1 => popup.scroll = (popup.scroll + TEXT_STEP).min(overflow),
            // Bumpers / PageUp / PageDown also scroll long dialog text (e.g. release notes).
            Key::PreviousTab if overflow > 0.0 => {
                popup.scroll = (popup.scroll.min(overflow) - TEXT_STEP * 2.0).max(0.0);
            }
            Key::NextTab if overflow > 0.0 => {
                popup.scroll = (popup.scroll + TEXT_STEP * 2.0).min(overflow);
            }
            Key::Up => popup.index = index.saturating_sub(1),
            Key::Down => popup.index = (index + 1).min(count.saturating_sub(1)),
            Key::Left if dialog == Dialog::Options => self.adjust_option(index, -1, false),
            Key::Right if dialog == Dialog::Options => self.adjust_option(index, 1, false),
            Key::Back => self.close_popup(),
            Key::Accept => self.choose(dialog, index),
            _ => {}
        }
    }

    fn close_popup(&mut self) {
        let Some(popup) = self.popups.pop() else { return };
        match popup.dialog {
            Dialog::Message => self.app.clear_message(),
            Dialog::Stop { resume, .. } => {
                if resume && self.app.player.active() {
                    self.app.player.set_paused(false);
                }
                // Resuming here is not a reason to bring the controls back.
                self.player.paused = self.app.player.active() && self.app.player.paused();
                self.hide_overlay();
            }
            _ if self.screen == Screen::Player && self.popups.is_empty() => self.pointer_moved(),
            _ => {}
        }
    }

    fn choose(&mut self, dialog: Dialog, index: usize) {
        match dialog {
            Dialog::Options if index < self.option_rows().len() => return self.adjust_option(index, 1, true),
            Dialog::Options if index == self.option_rows().len() => return self.open_dialog(Dialog::Info),
            Dialog::Item => {
                let action = self.item_actions().get(index).copied();
                self.close_popup();
                if let Some(action) = action {
                    self.item_action(action);
                }
                return;
            }
            Dialog::Quality if index == QUALITIES.len() => {
                self.player.stats = !self.player.stats;
                return;
            }
            Dialog::Quality if index == QUALITIES.len() + 1 => return self.open_dialog(Dialog::Info),
            Dialog::Stop { mark_watched: true, .. } if index == 1 => {
                self.popups.pop();
                return self.app.stop_playback_and_mark_watched();
            }
            Dialog::Stop { mark_watched: true, .. } if index == 2 => {
                self.popups.pop();
                return self.app.stop_playback();
            }
            Dialog::Stop { mark_watched: false, .. } if index == 1 => {
                self.popups.pop();
                return self.app.stop_playback();
            }
            _ => {}
        }
        let tracks = matches!(dialog, Dialog::Audio | Dialog::Subtitles)
            .then(|| self.live_tracks(dialog == Dialog::Subtitles).0[index].0);
        self.close_popup();
        match (dialog, index) {
            (Dialog::Exit, 1) => self.effects.push(Effect::Quit),
            (Dialog::SignOut, 1) => {
                self.settings_open = false;
                self.settings_return = None;
                self.app.logout();
            }
            (Dialog::Sort, _) => self.app.set_sort(SORTS[index]),
            (Dialog::Quality, _) if QUALITIES[index] != self.app.options().quality => {
                self.app.set_quality(QUALITIES[index])
            }
            (Dialog::Audio, _) if tracks != Some(self.app.options().audio) => {
                self.app.set_audio(tracks.unwrap_or(AUTOMATIC))
            }
            (Dialog::Subtitles, _) if tracks != Some(self.app.options().subtitle) => {
                self.app.set_subtitle(tracks.unwrap_or(OFF));
            }
            (Dialog::Update, 0) => {
                if let Some(offer) = &self.update_offer {
                    self.update_progress = UpdateProgress::Downloading(offer.version.clone());
                    self.effects.push(Effect::InstallUpdate);
                }
            }
            (Dialog::Update, 2) => {
                if let Some(offer) = &self.update_offer {
                    self.app.settings.set_skipped_update(&offer.version);
                }
            }
            (Dialog::UpdateReady, 0) => self.effects.push(Effect::Restart),
            (Dialog::SteamPrompt, 0) => self.request_steam_install(),
            (Dialog::SteamPrompt, 2) => self.app.settings.set_steam_prompt_dismissed(true),
            _ => {}
        }
    }

    pub fn configure_steam(&mut self, available: bool, installed: bool) {
        self.steam_available = available;
        self.steam_installed = installed;
    }

    fn request_steam_install(&mut self) {
        if self.steam_installing {
            return;
        }
        self.steam_installing = true;
        self.effects.push(Effect::InstallSteam);
    }

    pub fn steam_finished(&mut self, result: Result<String, String>) {
        self.steam_installing = false;
        match result {
            Ok(message) => {
                self.steam_installed = true;
                self.app.notify(&message);
            }
            Err(error) => self.app.notify(&error),
        }
        self.settle();
    }

    /// Collects artwork URLs from the user's loaded media items for the Steam grid background,
    /// preferring portrait posters first and falling back to wide stills/backdrops.
    pub fn media_artwork_urls(&self) -> Vec<String> {
        let mut portrait = Vec::new();
        let mut other = Vec::new();
        for shelf in self.app.shelves() {
            for item in &shelf.items {
                if !item.poster.url.is_empty() {
                    if item.image_aspect < 1.0 {
                        portrait.push(item.poster.url.clone());
                    } else {
                        other.push(item.poster.url.clone());
                    }
                } else if !item.backdrop.url.is_empty() {
                    other.push(item.backdrop.url.clone());
                }
            }
        }
        portrait.extend(other);
        portrait
    }

    fn request_update_action(&mut self) {
        match &self.update_progress {
            UpdateProgress::Checking | UpdateProgress::Downloading(_) => {}
            UpdateProgress::Ready(_) => self.open_dialog(Dialog::UpdateReady),
            UpdateProgress::Idle if self.update_offer.is_some() => self.open_dialog(Dialog::Update),
            UpdateProgress::Idle => {
                self.update_progress = UpdateProgress::Checking;
                self.effects.push(Effect::CheckUpdates { manual: true });
            }
        }
    }

    pub fn update_checked(&mut self, manual: bool, offer: Option<UpdateOffer>, error: Option<String>) {
        if matches!(self.update_progress, UpdateProgress::Checking) {
            self.update_progress = UpdateProgress::Idle;
        }
        if let Some(error) = error {
            if manual {
                self.app.notify(&error);
            }
            self.settle();
            return;
        }
        match offer {
            Some(offer) => {
                let skipped = !manual && self.app.settings.skipped_update() == offer.version;
                self.update_offer = Some(offer);
                if !skipped {
                    self.pending_update_dialog = true;
                }
            }
            None => {
                self.update_offer = None;
                if manual {
                    let msg = format!("Sofafin {} {}", env!("CARGO_PKG_VERSION"), self.tr().up_to_date_suffix);
                    self.app.notify(&msg);
                }
            }
        }
        self.settle();
    }

    pub fn update_installed(&mut self, version: String, error: Option<String>) {
        if let Some(error) = error {
            self.update_progress = UpdateProgress::Idle;
            self.app.notify(&error);
        } else {
            self.update_progress = UpdateProgress::Ready(version);
            self.pending_update_ready = true;
        }
        self.settle();
    }

    /// Chapters of the playing title as fractions of its length.
    pub fn chapter_marks(&self) -> Vec<f32> {
        let duration = self.app.player.duration();
        if duration <= 0.0 {
            return Vec::new();
        }
        let chapters = crate::playback::ordered_chapters(&self.app.current_item().chapters, duration);
        chapters.iter().map(|chapter| (chapter.ticks / TICKS / duration) as f32).filter(|&at| at > 0.0).collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OptionField {
    Version,
    Quality,
    Audio,
    Subtitles,
}

struct OptionRow {
    field: OptionField,
    label: &'static str,
    choices: Vec<(i64, String)>,
    current: usize,
}

fn action_item(label: &str, detail: &str) -> MenuItem {
    MenuItem {
        label: label.into(),
        detail: detail.into(),
        kind: MenuKind::Action,
        enabled: true,
        ..MenuItem::default()
    }
}

/// The letter a title is filed under. Leading articles are ignored, as Jellyfin does.
fn initial(item: &Item) -> Option<char> {
    let title = item.title.to_uppercase();
    let title = ["THE ", "A ", "AN "].iter().find_map(|article| title.strip_prefix(article)).unwrap_or(&title);
    title.chars().next().map(|c| if c.is_ascii_uppercase() { c } else { '#' })
}

/// The episode to continue with: a partly watched one, else the first unwatched after
/// the last watched one, else the beginning. Specials only count when nothing else exists.
fn next_up(seasons: &[Shelf]) -> Option<(usize, usize)> {
    let all: Vec<(usize, usize, &Item)> = seasons
        .iter()
        .enumerate()
        .flat_map(|(s, season)| season.items.iter().enumerate().map(move |(e, item)| (s, e, &**item)))
        .collect();
    let regular: Vec<_> = all.iter().filter(|(.., item)| item.season_number != Some(0)).copied().collect();
    let episodes = if regular.is_empty() { all } else { regular };
    let started = episodes.iter().rposition(|(.., item)| item.progress > 0.0);
    let unwatched = || {
        let after = episodes.iter().rposition(|(.., item)| item.played).map_or(0, |last| last + 1);
        (after..episodes.len()).find(|&i| !episodes[i].2.played)
    };
    let index = started.or_else(unwatched).unwrap_or(0);
    episodes.get(index).map(|&(season, episode, _)| (season, episode))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn season(states: &[(bool, f64)], number: i64) -> Shelf {
        let episode = |(played, progress): &(bool, f64)| {
            Rc::new(Item { played: *played, progress: *progress, season_number: Some(number), ..Item::default() })
        };
        Shelf { items: states.iter().map(episode).collect(), ..Shelf::default() }
    }

    #[test]
    fn next_up_prefers_the_episode_in_progress() {
        let (seen, new, half) = ((true, 0.0), (false, 0.0), (false, 0.5));
        assert_eq!(next_up(&[]), None);
        assert_eq!(next_up(&[season(&[new, new], 1)]), Some((0, 0)));
        assert_eq!(next_up(&[season(&[seen, seen], 1), season(&[seen, half, new], 2)]), Some((1, 1)));
        assert_eq!(next_up(&[season(&[seen, seen], 1), season(&[new], 2)]), Some((1, 0)));
        // Everything watched starts over; specials do not get in the way.
        assert_eq!(next_up(&[season(&[seen], 1)]), Some((0, 0)));
        assert_eq!(next_up(&[season(&[new], 0), season(&[seen, new], 1)]), Some((1, 1)));
        assert_eq!(next_up(&[season(&[new], 0)]), Some((0, 0)));
    }

    #[test]
    fn titles_are_filed_like_jellyfin_does() {
        let letter = |title: &str| initial(&Item { title: title.into(), ..Item::default() });
        assert_eq!(
            ["The Cartographer", "A Quiet Signal", "Marrow", "28 Days", "Éclair"].map(letter),
            ["C", "Q", "M", "#", "#"].map(|c| c.chars().next())
        );
        assert_eq!(letter(""), None);
    }
}
