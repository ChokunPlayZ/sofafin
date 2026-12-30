//! Shows the shell's state in the window: text, layout offsets, and pictures.

use crate::controller::{FILTERS, Shelf};
use crate::format;
use crate::i18n::{self, Language, Strings};
use crate::images::{Images, Size};
use crate::markdown;
use crate::model::{Artwork, Item};
use crate::player_ui::{Control, Prompt};
use crate::shell::{self, Action as Act, Dialog, LETTERS, MARGIN, Screen, Shell, TitleRow};
use crate::ui::{
    Action, Card, Glyph, Hint, Layer, Lead, MainWindow, MarkdownBlock, MenuItem, OnboardingView, Page, Playback,
    Preview, PromptKind, PromptView, Row, Shape, Span, StatRow, State, UiStrings, Zone,
};
use slint::platform::WindowEvent;
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

const GAP: f32 = 20.0;
const HINTS: f32 = 46.0;
const GRID_ROW: f32 = 292.0;
const SETTING_ROW: f32 = 60.0;
/// The largest logo in place of a title.
const LOGO_WIDTH: f32 = 420.0;
const LOGO_HEIGHT: f32 = 104.0;
/// Backdrops are soft enough that extra resolution is not worth the memory.
const BACKDROP_SCALE: f32 = 1.5;
/// Seconds between changes of the backdrop, so that each can fade in completely.
const BACKDROP_FADE: f64 = 0.25;

/// What a page shows. A new page fades in; changes within one do not.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    screen: Screen,
    titles: usize,
    title: String,
    tab: Option<usize>,
    searching: bool,
}

/// Two pictures that take turns behind the page.
#[derive(Default)]
struct Backdrop {
    wanted: Layer,
    shown: Layer,
    second: bool,
    changed: f64,
}

/// A list whose rows are only replaced when they change.
struct List<T: Clone + PartialEq + 'static> {
    rows: Rc<VecModel<T>>,
    model: ModelRc<T>,
}

impl<T: Clone + PartialEq + 'static> List<T> {
    fn new() -> List<T> {
        let rows = Rc::new(VecModel::default());
        List { model: rows.clone().into(), rows }
    }

    fn set(&self, wanted: Vec<T>) {
        while self.rows.row_count() > wanted.len() {
            self.rows.remove(self.rows.row_count() - 1);
        }
        for (index, value) in wanted.into_iter().enumerate() {
            match self.rows.row_data(index) {
                Some(current) if current == value => {}
                Some(_) => self.rows.set_row_data(index, value),
                None => self.rows.push(value),
            }
        }
    }
}

pub struct View {
    window: MainWindow,
    images: Rc<RefCell<Images>>,
    /// Physical pixels per interface pixel.
    scale: f32,
    /// The scale requested by the window system.
    system_scale: f32,
    size: (f32, f32),
    locate: i32,
    tabs: List<SharedString>,
    hints: List<Hint>,
    actions: List<Action>,
    rows: List<Row>,
    cards: Vec<List<Card>>,
    filters: List<SharedString>,
    grid: List<Card>,
    letters: List<SharedString>,
    onboarding_items: List<MenuItem>,
    onboarding_controls: List<Hint>,
    settings: List<MenuItem>,
    menu: List<MenuItem>,
    menu_blocks: List<MarkdownBlock>,
    menu_markdown_source: String,
    controls: List<Action>,
    marks: List<f32>,
    spans: List<Span>,
    stats: List<StatRow>,
    place: Option<Place>,
    lead_title: String,
    backdrop: Backdrop,
    /// Whether the window has been drawn since something new appeared.
    drawn: Rc<Cell<bool>>,
    watched: bool,
    credits: bool,
    /// Last ready trickplay tile for the current item, kept visible while another sheet loads.
    last_preview: Option<(String, i32, i32, i32, i32, i32)>,
    lang: Language,
}

impl View {
    pub fn new(window: MainWindow, images: Images) -> View {
        let images = Rc::new(RefCell::new(images));
        let view = View {
            window,
            images: images.clone(),
            scale: 0.0,
            system_scale: 1.0,
            size: (0.0, 0.0),
            locate: 0,
            tabs: List::new(),
            hints: List::new(),
            actions: List::new(),
            rows: List::new(),
            cards: Vec::new(),
            filters: List::new(),
            grid: List::new(),
            letters: List::new(),
            onboarding_items: List::new(),
            onboarding_controls: List::new(),
            settings: List::new(),
            menu: List::new(),
            menu_blocks: List::new(),
            menu_markdown_source: String::new(),
            controls: List::new(),
            marks: List::new(),
            spans: List::new(),
            stats: List::new(),
            place: None,
            lead_title: String::new(),
            backdrop: Backdrop::default(),
            drawn: Rc::new(Cell::new(true)),
            watched: false,
            credits: false,
            last_preview: None,
            lang: Language::En,
        };
        let state = view.window.global::<State>();
        state.on_picture(move |id| images.borrow().picture(id));
        state.set_tabs(view.tabs.model.clone());
        state.set_hints(view.hints.model.clone());
        state.set_actions(view.actions.model.clone());
        state.set_rows(view.rows.model.clone());
        state.set_filters(view.filters.model.clone());
        state.set_grid(view.grid.model.clone());
        state.set_letters(view.letters.model.clone());
        state.set_onboarding_items(view.onboarding_items.model.clone());
        state.set_onboarding_controls(view.onboarding_controls.model.clone());
        state.set_settings(view.settings.model.clone());
        state.set_menu(view.menu.model.clone());
        state.set_menu_blocks(view.menu_blocks.model.clone());
        state.set_controls(view.controls.model.clone());
        state.set_marks(view.marks.model.clone());
        state.set_spans(view.spans.model.clone());
        state.set_stats(view.stats.model.clone());
        view.filters.set(FILTERS.map(SharedString::from).to_vec());
        view
    }

    pub fn window(&self) -> &MainWindow {
        &self.window
    }

    /// Collects finished pictures. Returns whether the view should be updated.
    pub fn poll_images(&self, now: f64) -> bool {
        self.images.borrow_mut().poll(now)
    }

    pub fn images_idle(&self) -> bool {
        self.images.borrow().idle()
    }

    /// Asks the focused text field for its position, answered by `State.located`.
    pub fn locate_field(&mut self) {
        self.locate += 1;
        self.window.global::<State>().set_locate(self.locate);
    }

    /// Whether this text field has the keyboard. A new one takes a moment to appear.
    pub fn field_active(&self, field: shell::Field) -> bool {
        self.window.global::<State>().get_active_field() == field as i32
    }

    /// How much of the open dialog's text does not fit.
    pub fn text_overflow(&self) -> f32 {
        self.window.global::<State>().get_menu_overflow()
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Fits the interface to the window. Returns whether its size changed.
    pub fn fit(&mut self, shell: &mut Shell) -> bool {
        let window = self.window.window();
        let physical = window.size();
        if physical.width == 0 || physical.height == 0 {
            return false;
        }
        let current = window.scale_factor();
        if current != self.scale {
            // Someone else changed it: the window moved to a display with another scale.
            self.system_scale = current;
        }
        let (width, height) = (physical.width as f32, physical.height as f32);
        let scale = interface_scale(width, height, self.system_scale, shell.app.settings.ui_scale() as f32);
        let size = (width / scale, height / scale);
        if scale == current && size == self.size {
            return false;
        }
        self.scale = scale;
        self.size = size;
        window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
        window.dispatch_event(WindowEvent::Resized { size: slint::LogicalSize::new(size.0, size.1) });
        // Kept exactly as stored, so the comparison above recognizes it.
        self.scale = window.scale_factor();
        shell.size = size;
        true
    }

    fn pixels(&self, width: f32, height: f32, radius: f32) -> Size {
        let pixels = |value: f32| (value * self.scale).round() as u32;
        Size { width: pixels(width), height: pixels(height), radius: pixels(radius), contain: false }
    }

    fn picture(&self, art: &Artwork, size: Size) -> i32 {
        let url = fit_url(&art.url, size.width);
        self.images.borrow_mut().get(&Artwork { url, blur_hash: art.blur_hash.clone() }, size)
    }

    /// The renderer sets the result whenever it has drawn. Without one, nothing waits for it.
    pub fn watch_drawing(&mut self) -> Rc<Cell<bool>> {
        self.watched = true;
        self.drawn.clone()
    }

    /// Something new appears, and starts to move once it has been drawn.
    fn appeared(&self) {
        self.drawn.set(!self.watched);
    }

    /// Starts the animations that are due.
    pub fn animate(&mut self, now: f64) {
        if self.drawn.get() {
            let state = self.window.global::<State>();
            state.set_page_drawn(state.get_page_turn());
            state.set_lead_drawn(state.get_lead_turn());
            state.set_credits_drawn(self.credits);
        }
        self.change_backdrop(now);
    }

    /// Fades to the backdrop that was asked for last. While titles go by quickly, some are skipped.
    fn change_backdrop(&mut self, now: f64) {
        let backdrop = &mut self.backdrop;
        let other = backdrop.wanted.art != backdrop.shown.art;
        if backdrop.wanted == backdrop.shown || (other && now - backdrop.changed < BACKDROP_FADE) {
            return;
        }
        if other {
            backdrop.second = !backdrop.second;
            backdrop.changed = now;
        }
        backdrop.shown = backdrop.wanted.clone();
        let state = self.window.global::<State>();
        match backdrop.second {
            true => state.set_backdrop_b(backdrop.shown.clone()),
            false => state.set_backdrop_a(backdrop.shown.clone()),
        }
        state.set_backdrop_second(backdrop.second);
    }

    /// Fades in a page that has just been opened.
    fn turn_page(&mut self, shell: &Shell, screen: Screen) {
        let library = screen == Screen::Library;
        let titles = if screen == Screen::Title { shell.titles.as_slice() } else { &[] };
        let place = Place {
            screen,
            titles: titles.len(),
            title: titles.last().map(|page| page.item.id.clone()).unwrap_or_default(),
            tab: if library { shell.active_tab() } else { None },
            searching: library && shell.search.is_some(),
        };
        if self.place.as_ref() != Some(&place) {
            self.place = Some(place);
            let state = self.window.global::<State>();
            state.set_page_turn(!state.get_page_turn());
            self.appeared();
        }
    }

    pub fn sync(&mut self, shell: &Shell) {
        self.lang = shell.language();
        self.images.borrow_mut().begin();
        let screen = shell.screen();
        self.turn_page(shell, screen);
        if self.credits != shell.credits_screen() {
            self.credits = !self.credits;
            self.appeared();
        }
        if !matches!(screen, Screen::Home | Screen::Title | Screen::Player) {
            self.backdrop.wanted.art = 0;
        }
        self.sync_chrome(shell, screen);
        match screen {
            Screen::Home => self.sync_home(shell),
            Screen::Title => self.sync_title(shell),
            Screen::Library => self.sync_library(shell),
            Screen::Settings => self.sync_settings(shell),
            Screen::Onboarding => self.sync_onboarding(shell),
            Screen::Player => self.sync_player(shell),
            Screen::SignIn => {
                let state = self.window.global::<State>();
                state.set_server(shell.fields[0].as_str().into());
                state.set_username(shell.fields[1].as_str().into());
                state.set_password(shell.fields[2].as_str().into());
                state.set_remember(shell.remember);
            }
            Screen::Connecting => {}
        }
        if screen != Screen::SignIn {
            self.window.global::<State>().set_password(SharedString::new());
        }
        self.sync_menu(shell);
    }

    fn sync_chrome(&self, shell: &Shell, screen: Screen) {
        let state = self.window.global::<State>();
        let tr = shell.tr();
        state.set_tr(ui_strings(tr));
        self.filters.set(FILTERS.map(|key| SharedString::from(tr.filter_label(key))).to_vec());
        let browsing = shell.app.signed_in() && screen != Screen::Player;
        let tabs = if browsing { shell.tabs() } else { Vec::new() };
        let selected = match shell.focus.zone {
            Zone::Top if shell.focus.index < tabs.len() => shell.focus.index,
            _ => shell.active_tab().unwrap_or(0),
        };
        let widths: Vec<f32> = tabs.iter().map(|name| text_width(name) + 32.0).collect();
        let keys = if shell.gamepad { 80.0 } else { 0.0 };
        state.set_tabs_offset(centred(&widths, selected, shell.size.0 - 400.0 - keys));
        self.tabs.set(tabs.into_iter().map(SharedString::from).collect());
        state.set_tab(if screen == Screen::Settings { -1 } else { shell.active_tab().map_or(-1, |tab| tab as i32) });
        state.set_bar_buttons(browsing);
        state.set_gamepad(shell.gamepad);
        state.set_initial(
            shell.app.username().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into(),
        );
        let portrait = Artwork { url: shell.app.profile_image().into(), blur_hash: String::new() };
        state.set_portrait(self.picture(&portrait, self.pixels(44.0, 44.0, 22.0)));
        state.set_bar_solid(false);
        self.hints.set(hints(shell, screen));

        state.set_page(match screen {
            Screen::Connecting => Page::Connecting,
            Screen::Onboarding => Page::Onboarding,
            Screen::SignIn => Page::SignIn,
            Screen::Home => Page::Home,
            Screen::Library => Page::Library,
            Screen::Title => Page::Title,
            Screen::Settings => Page::Settings,
            Screen::Player => Page::Player,
        });
        // While a menu is open nothing behind it looks selected.
        state.set_zone(if shell.popups.is_empty() { shell.focus.zone } else { Zone::Menu });
        state.set_row(shell.focus.row as i32);
        state.set_index(shell.focus.index as i32);
        state.set_status(status(shell, screen).into());
    }

    // Shelves

    /// Shows the part of a list that is on screen, and a margin for scrolling.
    fn cards(&mut self, row: usize, count: usize, strip: &Strip, card: impl Fn(&View, usize) -> Card) -> ModelRc<Card> {
        while self.cards.len() <= row {
            self.cards.push(List::new());
        }
        let cards = ring(strip.visible(count), count).into_iter().map(|index| card(self, index)).collect();
        self.cards[row].set(cards);
        self.cards[row].model.clone()
    }

    fn shelf_row(
        &mut self,
        number: usize,
        shelf: &Shelf,
        shape: Shape,
        selected: usize,
        load: bool,
        season: bool,
    ) -> Row {
        let tr = i18n::strings(self.lang);
        let mut strip = Strip::new(shape, self.size.0, 0.0);
        if shelf.items.is_empty() {
            let count = if shelf.loading { 8 } else { 0 };
            let cards = self.cards(number, count, &strip, |_, index| blank_card(index));
            let message = if shelf.loading {
                String::new()
            } else if shelf.error.is_empty() {
                tr.no_episodes.into()
            } else {
                shelf.error.clone()
            };
            return Row { shape, message: message.into(), cards, ..Row::default() };
        }
        strip.offset = strip.follow(selected, shelf.items.len());
        let cards = self.cards(number, shelf.items.len(), &strip, |view, index| {
            view.item_card(&shelf.items[index], index, shape, season, load)
        });
        Row { shape, offset: strip.offset, selected: selected as i32, cards, ..Row::default() }
    }

    fn item_card(&self, item: &Item, index: usize, shape: Shape, season: bool, load: bool) -> Card {
        let lang = self.lang;
        let (width, height) = card_size(shape);
        let art = if shape == Shape::Wide { still(item) } else { &item.poster };
        let (title, detail) = if season {
            let left = format::remaining_localized(item, lang);
            (format::numbered(item), if left.is_empty() { format::duration(item.runtime) } else { left })
        } else {
            let (title, detail) = format::playing(item);
            let left = format::remaining_localized(item, lang);
            (
                title,
                if detail.is_empty() || (shape == Shape::Wide && !item.is_episode() && !left.is_empty()) {
                    left
                } else {
                    detail
                },
            )
        };
        Card {
            index: index as i32,
            art: if load { self.picture(art, self.pixels(width, height, 8.0)) } else { 0 },
            title: title.into(),
            detail: detail.into(),
            progress: item.progress as f32,
            watched: item.played,
            blank: false,
        }
    }

    fn sync_home(&mut self, shell: &Shell) {
        let tr = shell.tr();
        let top = shell.shelf_top();
        let lead_height = top - 30.0;
        let current = shell.home_row();
        let shelves = shell.home_rows();
        let mut rows = Vec::new();
        let mut y = 0.0;
        let mut scroll = 0.0;
        for (number, &(index, shelf)) in shelves.iter().enumerate() {
            // Continue watching and Up next show stills; everything else is posters.
            let shape = if index < 2 { Shape::Wide } else { Shape::Poster };
            if number == current {
                scroll = y;
            }
            let near = number + 1 >= current && number <= current + 1;
            let mut row = self.shelf_row(number, shelf, shape, shell.home_position(&shelf.title), near, false);
            row.heading = tr.shelf_title(&shelf.title).into();
            row.top = y;
            y += strip_height(shape, true) + 34.0;
            rows.push(row);
        }
        self.rows.set(rows);

        let mut lead = Lead::default();
        if let Some(item) = shell.featured() {
            let (title, detail) = format::playing(&item);
            let logo_height = (lead_height - 230.0).clamp(52.0, LOGO_HEIGHT);
            // Titles beside this one are likely next. Asked for first, so that this one loads first.
            if let Some((_, shelf)) = shelves.get(current) {
                let position = shell.home_position(&shelf.title);
                for near in [position + 2, position.wrapping_sub(1), position + 1] {
                    if let Some(item) = shelf.items.get(near) {
                        self.logo(item, logo_height);
                    }
                }
            }
            lead = self.lead(&item, &title, (lead_height + 210.0).min(self.size.1), logo_height);
            lead.facts = if item.is_episode() {
                format::join([detail, format::duration(item.runtime)]).into()
            } else {
                format::facts(&item).into()
            };
            let actions = if shell.featured_actions().is_empty() { 0.0 } else { 76.0 };
            let heading = match lead.small_title {
                _ if lead.logo != 0 => lead.logo_height + 6.0,
                true => 104.0,
                false => 60.0,
            };
            let room = lead_height - 72.0 - heading - actions;
            if room < 36.0 {
                lead.facts = SharedString::new();
            }
            // Barely a line fits beside a large interface scale.
            lead.small_title |= room < 0.0;
            lead.overview_lines = ((room - 36.0 - 12.0) / 25.0).clamp(0.0, 3.0) as i32;
        } else {
            self.backdrop.wanted.art = 0;
        }
        let state = self.window.global::<State>();
        if lead.title != self.lead_title.as_str() {
            self.lead_title = lead.title.to_string();
            state.set_lead_turn(!state.get_lead_turn());
            self.appeared();
        }
        state.set_lead(lead);
        state.set_lead_height(lead_height);
        state.set_rows_top(top);
        state.set_scroll(scroll);
        let playable = shell.featured().map(|item| if item.progress > 0.0 { tr.resume } else { tr.play });
        let action = |action: &Act| match action {
            Act::Play => Action { glyph: Glyph::Play, label: playable.unwrap_or(tr.play).into() },
            _ => Action { glyph: Glyph::Info, label: tr.more_info.into() },
        };
        state.set_actions_offset(0.0);
        self.actions.set(shell.featured_actions().iter().map(action).collect());
    }

    /// A picture as wide as the window.
    fn backdrop_size(&self, height: f32) -> Size {
        let scale = self.scale.min(BACKDROP_SCALE);
        Size {
            width: (self.size.0 * scale).round() as u32,
            height: (height * scale).round() as u32,
            radius: 0,
            contain: false,
        }
    }

    /// The title as a graphic, or 0 while there is none.
    fn logo(&self, item: &Item, height: f32) -> i32 {
        self.picture(&item.logo, Size { contain: true, ..self.pixels(LOGO_WIDTH, height, 0.0) })
    }

    /// The heading of a page. Also asks for the title's backdrop.
    fn lead(&mut self, item: &Item, title: &str, backdrop_height: f32, logo_height: f32) -> Lead {
        let logo = self.logo(item, logo_height);
        let shown = self.images.borrow().picture(logo).size();
        let size = self.backdrop_size(backdrop_height);
        self.backdrop.wanted = Layer { art: self.picture(&item.backdrop, size), height: backdrop_height };
        Lead {
            logo,
            logo_width: shown.width as f32 / self.scale,
            logo_height: shown.height as f32 / self.scale,
            title: title.into(),
            overview: item.overview.as_str().into(),
            overview_lines: 3,
            // About one line of the large size.
            small_title: text_width(title) * 3.0 > 620.0,
            ..Lead::default()
        }
    }

    fn sync_title(&mut self, shell: &Shell) {
        let (Some(detail), Some(page)) = (shell.app.detail(), shell.titles.last()) else { return };
        let lang = shell.language();
        let tr = shell.tr();
        let item = &detail.item;
        let series = item.is_series();
        let lead_height = (if series { 434.0f32 } else { 470.0 }).min(self.size.1 - 90.0).max(0.0);
        let mut lead = self.lead(item, &item.title, (lead_height + 150.0).min(self.size.1), LOGO_HEIGHT);
        // The logo names the series, and the heading it replaces names the episode.
        let other_name = match item.is_episode() {
            true if lead.logo != 0 => item.title.clone(),
            true => item.series_name.clone(),
            false => String::new(),
        };
        lead.facts = format::join([other_name, format::facts(item)]).into();
        let target = shell.play_target();
        if let Some(target) = target.as_ref().filter(|target| target.progress > 0.0) {
            lead.progress = target.progress as f32;
            let code = if series { target.episode_code() } else { String::new() };
            lead.note = format::join([code, format::remaining_localized(target, lang)]).into();
        }

        let title_rows = shell.title_rows();
        let mut rows = Vec::new();
        let mut y = lead_height + 34.0;
        let mut scroll = 0.0;
        for (number, kind) in title_rows.iter().enumerate() {
            let focused = shell.focus.zone == Zone::Row && shell.focus.row == number;
            let selected = if focused { shell.focus.index } else { 0 };
            let mut row = match kind {
                TitleRow::Seasons => self.season_tabs(shell, page.season),
                TitleRow::Episodes => match shell.season() {
                    Some(season) => {
                        let selected = if focused { selected } else { shell.episode_position() };
                        self.shelf_row(number, season, Shape::Wide, selected, true, true)
                    }
                    None => Row::default(),
                },
                TitleRow::Following => {
                    let next = detail.next_episode.clone().unwrap_or_default();
                    let strip = Strip::new(Shape::Wide, self.size.0, 0.0);
                    let cards =
                        self.cards(number, 1, &strip, |view, _| view.item_card(&next, 0, Shape::Wide, true, true));
                    Row { shape: Shape::Wide, heading: tr.next_episode.into(), cards, ..Row::default() }
                }
                TitleRow::Chapters => self.chapter_row(number, item, selected, tr),
                TitleRow::Cast => self.cast_row(number, item, selected, tr),
            };
            row.top = y;
            let height = match kind {
                TitleRow::Seasons => 40.0,
                TitleRow::Episodes => strip_height(Shape::Wide, false),
                TitleRow::Cast => strip_height(Shape::Person, true),
                _ => strip_height(Shape::Wide, true),
            };
            if focused {
                // Season tabs bring their episodes into view.
                let bottom =
                    y + if *kind == TitleRow::Seasons { 56.0 + strip_height(Shape::Wide, false) } else { height };
                scroll = (bottom + HINTS + 14.0 - self.size.1).clamp(0.0, (y - 92.0).max(0.0));
            }
            y += height + if *kind == TitleRow::Seasons { 16.0 } else { 34.0 };
            rows.push(row);
        }
        let message = if detail.seasons_loading && detail.seasons.is_empty() {
            tr.loading_episodes
        } else {
            detail.seasons_error.as_str()
        };
        if !message.is_empty() {
            rows.push(Row { shape: Shape::Tabs, message: message.into(), top: y, ..Row::default() });
        }
        self.rows.set(rows);

        let play = |label: &str| match &target {
            Some(target) if series => format!("{label} {}", target.episode_code()).trim_end().to_string(),
            _ => label.to_string(),
        };
        let resume = target.as_ref().is_some_and(|target| target.progress > 0.0);
        let action = |action: &Act| {
            let (glyph, label) = match action {
                Act::Play => (Glyph::Play, play(if resume { tr.resume } else { tr.play })),
                Act::Restart => (Glyph::Restart, tr.restart.into()),
                Act::Episodes => (Glyph::Play, tr.play.into()),
                Act::Browse => (Glyph::Right, tr.browse.into()),
                Act::Favorite if item.favorite => (Glyph::HeartFilled, tr.favorite.into()),
                Act::Favorite => (Glyph::Heart, tr.favorite.into()),
                Act::Watched if item.played => (Glyph::Check, tr.watched.into()),
                Act::Watched => (Glyph::None, tr.mark_watched.into()),
                Act::Options => (Glyph::Options, tr.options.into()),
                Act::Series => (Glyph::Right, tr.go_to_series.into()),
                Act::Details => (Glyph::Info, tr.more_info.into()),
            };
            Action { glyph, label: label.into() }
        };
        let actions: Vec<Action> = shell.title_actions().iter().map(action).collect();
        let widths: Vec<f32> = actions.iter().map(|action| text_width(&action.label) + 90.0).collect();
        let focused = if shell.focus.zone == Zone::Lead { shell.focus.index } else { 0 };
        let actions_offset = centred(&widths, focused, self.size.0 - 2.0 * MARGIN);
        self.actions.set(actions);
        let state = self.window.global::<State>();
        state.set_lead(lead);
        state.set_lead_height(lead_height);
        state.set_scroll(scroll);
        state.set_bar_solid(scroll > 0.0);
        state.set_actions_offset(actions_offset);
    }

    fn season_tabs(&mut self, shell: &Shell, selected: usize) -> Row {
        let seasons = shell.app.detail().map_or(&[][..], |detail| &detail.seasons);
        let widths: Vec<f32> = seasons.iter().map(|season| text_width(&season.title) + 36.0).collect();
        let tab = |(index, season): (usize, &Shelf)| Card {
            index: index as i32,
            title: season.title.as_str().into(),
            ..Card::default()
        };
        // Tabs differ in width, so all of them exist.
        if self.cards.is_empty() {
            self.cards.push(List::new());
        }
        self.cards[0].set(seasons.iter().enumerate().map(tab).collect());
        Row {
            shape: Shape::Tabs,
            offset: centred(&widths, selected, self.size.0 - 2.0 * MARGIN),
            selected: selected as i32,
            cards: self.cards[0].model.clone(),
            ..Row::default()
        }
    }

    fn chapter_row(&mut self, number: usize, item: &Item, selected: usize, tr: &'static Strings) -> Row {
        let count = item.chapters.len();
        let mut strip = Strip::new(Shape::Wide, self.size.0, 0.0);
        strip.offset = strip.follow(selected, count);
        let cards = self.cards(number, count, &strip, |view, index| {
            let chapter = &item.chapters[index];
            let art = if chapter.art.url.is_empty() { still(item) } else { &chapter.art };
            let (width, height) = card_size(Shape::Wide);
            let title = if chapter.name.is_empty() {
                format!("{} {}", tr.chapter_word, index + 1)
            } else {
                chapter.name.clone()
            };
            Card {
                index: index as i32,
                art: view.picture(art, view.pixels(width, height, 8.0)),
                title: title.into(),
                detail: format::clock(chapter.ticks / crate::playback::TICKS).into(),
                ..Card::default()
            }
        });
        Row { shape: Shape::Wide, heading: tr.chapters.into(), offset: strip.offset, cards, ..Row::default() }
    }

    fn cast_row(&mut self, number: usize, item: &Item, selected: usize, tr: &'static Strings) -> Row {
        let count = item.people.len();
        let mut strip = Strip::new(Shape::Person, self.size.0, 0.0);
        strip.offset = strip.follow(selected, count);
        let cards = self.cards(number, count, &strip, |view, index| {
            let person = &item.people[index];
            Card {
                index: index as i32,
                art: view.picture(&person.portrait, view.pixels(132.0, 132.0, 66.0)),
                title: person.name.as_str().into(),
                detail: person.role.as_str().into(),
                ..Card::default()
            }
        });
        Row { shape: Shape::Person, heading: tr.cast_and_crew.into(), offset: strip.offset, cards, ..Row::default() }
    }

    fn sync_library(&mut self, shell: &Shell) {
        let tr = shell.tr();
        let state = self.window.global::<State>();
        let columns = shell.columns();
        let loading = shell.app.shelves().first().is_some_and(|shelf| shelf.loading);
        let items = if shell.has_results() { shell.grid() } else { &[] };
        let count = if items.is_empty() && loading && shell.has_results() { columns * 2 } else { items.len() };
        let height = self.size.1 - 144.0 - HINTS;
        let (offset, visible) = grid_window(shell.grid_position(), columns, count, height);
        let cards = ring(visible, count).into_iter().map(|index| match items.get(index) {
            Some(item) => self.item_card(item, index, Shape::Grid, false, true),
            None => blank_card(index),
        });
        self.grid.set(cards.collect());
        let total_height = count.div_ceil(columns) as f32 * GRID_ROW;
        state.set_columns(columns as i32);
        state.set_grid_scroll(offset);
        state.set_grid_visible(if total_height > 0.0 { (height / total_height).min(1.0) } else { 1.0 });
        state.set_grid_position((offset / (total_height - height).max(1.0)).min(1.0));

        state.set_searching(shell.search.is_some());
        state.set_query(shell.search.as_deref().unwrap_or_default().into());
        state.set_filter(FILTERS.iter().position(|&filter| filter == shell.app.filter()).unwrap_or(0) as i32);
        state.set_sort(tr.sort_label(shell.app.sort()).into());
        let total = if shell.has_results() { shell.app.total() } else { 0 };
        let noun = if total == 1 { tr.title_singular } else { tr.title_plural };
        state.set_count(match total {
            0 => SharedString::new(),
            _ if shell.focus.zone == Zone::Grid => format!("{} {} {total}", shell.focus.index + 1, tr.of_word).into(),
            _ => format!("{total} {noun}").into(),
        });
        let letters = if shell.has_letters() { LETTERS } else { "" };
        self.letters.set(letters.chars().map(|letter| String::from(letter).into()).collect());
        state.set_letter(shell.app.letter().and_then(|letter| LETTERS.find(letter)).map_or(-1, |index| index as i32));
        state.set_bar_solid(offset > 0.0);
    }

    fn sync_settings(&self, shell: &Shell) {
        let state = self.window.global::<State>();
        let settings = shell.settings();
        let top = if self.size.0 < 1000.0 { 164.0 } else { 104.0 };
        let height = self.size.1 - top - HINTS;
        let index = if shell.focus.zone == Zone::Settings { shell.focus.index } else { 0 };
        let last = (settings.len() as f32 * SETTING_ROW - height).max(0.0);
        state.set_settings_row(index as i32);
        // One more row stays visible in the direction of travel.
        state.set_settings_scroll(((index + 2) as f32 * SETTING_ROW - height).clamp(0.0, last));
        self.settings.set(settings.into_iter().map(|setting| shell.setting_item(setting)).collect());
    }

    fn sync_onboarding(&self, shell: &Shell) {
        let tr = shell.tr();
        let state = self.window.global::<State>();
        let (title, body) = match shell.onboarding_step {
            0 => (tr.onboarding_welcome_title, tr.onboarding_welcome_body),
            1 => (tr.onboarding_prefs_title, tr.onboarding_prefs_body),
            _ => (tr.onboarding_controls_title, tr.onboarding_controls_body),
        };
        state.set_onboarding(OnboardingView {
            step: shell.onboarding_step as i32,
            title: title.into(),
            body: body.into(),
        });
        self.onboarding_items.set(shell.onboarding_items());
        let pad = shell.gamepad;
        let item = |pad_key: &str, kb_key: &str, label: &str| Hint {
            key: if pad { pad_key } else { kb_key }.into(),
            label: label.into(),
        };
        self.onboarding_controls.set(vec![
            item("D-pad", "Arrows", tr.onboarding_ctrl_nav),
            item("A", "Enter", tr.onboarding_ctrl_select),
            item("B", "Esc", tr.onboarding_ctrl_back),
            item("X", "Space", tr.onboarding_ctrl_extra),
            item("Y", "F", tr.onboarding_ctrl_search),
            item("LB / RB", "PgUp/Dn", tr.onboarding_ctrl_tabs),
            item("Menu", "F1", tr.onboarding_ctrl_settings),
            item("View", "I / N", tr.onboarding_ctrl_info),
        ]);
    }

    fn sync_menu(&mut self, shell: &Shell) {
        let state = self.window.global::<State>();
        state.set_menu_open(!shell.popups.is_empty());
        let Some(popup) = shell.popups.last() else { return };
        let (title, text) = shell.dialog_text();
        state.set_menu_title(title.into());
        if popup.dialog == Dialog::Update {
            if self.menu_markdown_source != text {
                self.menu_blocks.set(markdown::render(&text));
                self.menu_markdown_source = text.clone();
            }
        } else {
            if !self.menu_markdown_source.is_empty() {
                self.menu_markdown_source.clear();
            }
            self.menu_blocks.set(Vec::new());
        }
        state.set_menu_text(text.into());
        state.set_menu_index(popup.index as i32);
        state.set_menu_scroll(popup.scroll);
        state.set_menu_width(match popup.dialog {
            Dialog::Sort => 340.0,
            Dialog::Options | Dialog::Info => 620.0,
            Dialog::Update => 640.0,
            Dialog::SteamPrompt => 540.0,
            _ => 460.0,
        });
        self.menu.set(shell.menu_items());
    }

    // Player

    fn sync_player(&mut self, shell: &Shell) {
        let tr = shell.tr();
        let state = self.window.global::<State>();
        let (app, player, ui) = (&shell.app, &shell.app.player, &shell.player);
        let item = app.current_item();
        let duration = player.duration();
        let fraction = |seconds: f64| if duration > 0.0 { (seconds / duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let (title, detail) = format::playing(item);
        let position = player.position();
        let left = (duration - position).max(0.0);
        let status = if app.playback_pending() || (player.loading() && !player.has_frame()) {
            tr.loading.to_string()
        } else if player.loading() {
            let percent = player.buffer_percent();
            let percent = if percent > 0 { format!("{} {percent}%", tr.buffering) } else { tr.buffering.into() };
            format::join([percent, player.network_speed().map(format::transfer_rate).unwrap_or_default()])
        } else {
            String::new()
        };
        state.set_playback(Playback {
            title: title.into(),
            detail: detail.into(),
            ends: if duration > 0.0 {
                format!("{} {}", tr.ends_prefix, time_after(left)).into()
            } else {
                SharedString::new()
            },
            overview: item.overview.as_str().into(),
            position: format::clock(position).into(),
            duration: format::clock(duration).into(),
            played: fraction(position),
            buffered: fraction(player.buffered_position()),
            covered: !player.has_frame(),
            status: status.into(),
            controls: ui.controls,
            pause_screen: ui.pause_screen,
            credits: shell.credits_screen(),
            aspect: player.aspect() as f32,
        });
        let control = |control: &Control| {
            let (glyph, label) = match control {
                Control::Pause if player.paused() => (Glyph::Play, tr.play),
                Control::Pause => (Glyph::Pause, tr.pause),
                Control::Stop => (Glyph::Stop, tr.stop),
                Control::Audio => (Glyph::Audio, tr.audio),
                Control::Subtitles => (Glyph::Subtitles, tr.subtitles),
                Control::Quality => (Glyph::Quality, tr.quality),
                Control::Next => (Glyph::Next, tr.next_episode),
            };
            Action { glyph, label: label.into() }
        };
        self.controls.set(shell.controls().iter().map(control).collect());
        self.marks.set(shell.chapter_marks());
        let bar_width = (self.size.0 - 2.0 * MARGIN).max(1.0);
        self.spans.set(layout_spans(app.segments(), duration, bar_width, |kind| tr.segment_label(kind).into()));
        state.set_stats_open(ui.stats);
        self.stats.set(if ui.stats { player_stats(shell) } else { Vec::new() });

        let mut preview = Preview::default();
        if let Some(at) = ui.preview {
            preview = Preview {
                shown: true,
                at: fraction(at),
                time: format::clock(at).into(),
                context: shell.seek_context(at).into(),
                ..preview
            };
            if let Some(frame) = app.trickplay_frame(at) {
                let sheet = self.images.borrow_mut().get_preview(&frame.url);
                if sheet != 0 {
                    preview.sheet = sheet;
                    preview.column = frame.column as i32;
                    preview.row = frame.row as i32;
                    preview.tile_width = frame.width as i32;
                    preview.tile_height = frame.height as i32;
                    self.last_preview = Some((
                        item.id.clone(),
                        preview.sheet,
                        preview.column,
                        preview.row,
                        preview.tile_width,
                        preview.tile_height,
                    ));
                } else if let Some((id, last_sheet, col, row, tw, th)) = &self.last_preview
                    && id == &item.id
                    && self.images.borrow_mut().keep(*last_sheet)
                {
                    preview.sheet = *last_sheet;
                    preview.column = *col;
                    preview.row = *row;
                    preview.tile_width = *tw;
                    preview.tile_height = *th;
                }
            }
        } else {
            self.last_preview = None;
            self.images.borrow_mut().clear_preview();
        }
        state.set_preview(preview);

        // The credits screen keeps its texts until it has faded out.
        let leaving = self.window.get_shrink() > 0.0;
        let kept = if leaving { state.get_prompt() } else { PromptView::default() };
        let prompt = match (shell.prompt(), app.next_episode()) {
            (Some(Prompt::Skip(kind)), _) => PromptView {
                kind: PromptKind::Skip,
                label: format!("{} {}", tr.skip_prefix, tr.segment_label(kind).to_lowercase()).into(),
                ..kept
            },
            (Some(Prompt::Next), Some(next)) => PromptView {
                kind: PromptKind::Next,
                heading: match left.ceil() {
                    _ if player.paused() => tr.next_episode.into(),
                    left if left < 60.0 => format!("{} {left} s", tr.next_episode_in).into(),
                    left => format!("{} {}", tr.next_episode_in, format::clock(left)).into(),
                },
                title: next.title.as_str().into(),
                detail: format::join([next.episode_code(), format::duration(next.runtime)]).into(),
                overview: next.overview.as_str().into(),
                art: self.picture(still(next), self.backdrop_size(self.size.1)),
                progress: shell.credits_progress() as f32,
                ..PromptView::default()
            },
            _ if leaving => return,
            _ => kept,
        };
        state.set_prompt(prompt);
    }
}

/// How large interface pixels are drawn: at least the system's scale, larger on big
/// screens seen from a distance, times the user's preference.
fn interface_scale(width: f32, height: f32, system: f32, preference: f32) -> f32 {
    system.max((width / 1280.0).min(height / 720.0)).max(0.25) * preference
}

/// Builds the rows for the live "Stats for nerds" HUD overlay.
fn player_stats(shell: &Shell) -> Vec<StatRow> {
    let tr = shell.tr();
    let app = &shell.app;
    let player = &app.player;
    let stats = player.stats();
    let row = |label: &str, value: String| StatRow { label: label.into(), value: value.into() };
    let method = match app.play_method() {
        Some(crate::playback::Method::DirectPlay) => tr.direct_play,
        Some(crate::playback::Method::Transcode) => tr.transcoding,
        None => "—",
    };
    let source_summary = app.current_source().media_info.lines().next().unwrap_or("").to_string();
    let playback = if source_summary.is_empty() { method.into() } else { format!("{method} · {source_summary}") };

    let mut video_parts = Vec::new();
    if !stats.video_codec.is_empty() {
        video_parts.push(stats.video_codec.clone());
    }
    if stats.video_width > 0 && stats.video_height > 0 {
        video_parts.push(format!("{}×{}", stats.video_width, stats.video_height));
    }
    if !stats.pixel_format.is_empty() {
        video_parts.push(stats.pixel_format.clone());
    }
    let video = if video_parts.is_empty() { "—".into() } else { video_parts.join(" · ") };

    let decoder = if stats.hwdec_current.is_empty() || stats.hwdec_current == "no" {
        tr.stats_software.into()
    } else {
        format!("{} ({})", tr.stats_hardware, stats.hwdec_current)
    };

    let fps = match (stats.estimated_fps > 0.0, stats.container_fps > 0.0) {
        (true, true) => format!("{:.2} / {:.2} fps", stats.estimated_fps, stats.container_fps),
        (true, false) => format!("{:.2} fps", stats.estimated_fps),
        (false, true) => format!("{:.2} fps", stats.container_fps),
        (false, false) => "—".into(),
    };

    let bitrate = |bps: f64| -> String {
        if bps >= 1_000_000.0 {
            format!("{:.1} Mbps", bps / 1_000_000.0)
        } else if bps >= 1_000.0 {
            format!("{} kbps", (bps / 1_000.0).round() as i64)
        } else {
            String::new()
        }
    };

    let mut audio_parts = vec![player.audio_track().to_string()];
    if !stats.audio_codec.is_empty() {
        audio_parts.push(stats.audio_codec.clone());
    }
    if stats.audio_channels > 0 {
        audio_parts.push(format!("{} ch", stats.audio_channels));
    }
    if stats.audio_sample_rate > 0 {
        audio_parts.push(format!("{:.1} kHz", stats.audio_sample_rate as f64 / 1000.0));
    }
    let audio_rate = bitrate(stats.audio_bitrate);
    if !audio_rate.is_empty() {
        audio_parts.push(audio_rate);
    }

    let ahead = (player.buffered_position() - player.position()).max(0.0);
    let mut cache_parts = vec![format!("{ahead:.1} s")];
    if stats.cache_bytes > 0 {
        cache_parts.push(format!("{:.1} MiB", stats.cache_bytes as f64 / (1024.0 * 1024.0)));
    }
    if player.fully_buffered() {
        cache_parts.push(tr.stats_cached.into());
    } else if let Some(speed) = player.network_speed() {
        cache_parts.push(format::transfer_rate(speed));
    }

    let mut rows = vec![
        row(tr.stats_playback, playback),
        row(tr.stats_video, video),
        row(tr.stats_decoder, decoder),
        row(tr.stats_fps, fps),
    ];
    let video_rate = bitrate(stats.video_bitrate);
    if !video_rate.is_empty() {
        rows.push(row(tr.stats_video_bitrate, video_rate));
    }
    rows.push(row(
        tr.stats_dropped,
        format!("{}: {} · {}: {}", tr.stats_vo, stats.dropped_vo, tr.stats_decoder_short, stats.dropped_decoder),
    ));
    rows.push(row(tr.stats_avsync, format!("{:+.1} ms", stats.avsync * 1000.0)));
    rows.push(row(tr.stats_audio, audio_parts.join(" · ")));
    rows.push(row(tr.stats_subtitles, player.subtitle_track().into()));
    rows.push(row(tr.stats_buffer, cache_parts.join(" · ")));
    rows
}

fn ui_strings(tr: &'static Strings) -> UiStrings {
    UiStrings {
        search: tr.search.into(),
        settings: tr.settings.into(),
        account: tr.account.into(),
        search_placeholder: tr.search_placeholder.into(),
        sort_prefix: tr.sort_prefix.into(),
        sign_in_prompt: tr.sign_in_prompt.into(),
        server_address: tr.server_address.into(),
        username: tr.username.into(),
        password: tr.password.into(),
        stay_signed_in: tr.stay_signed_in.into(),
        sign_in: tr.sign_in.into(),
        position: tr.position.into(),
        play_now: tr.play_now.into(),
        watch_credits: tr.watch_credits.into(),
        stop: tr.stop.into(),
        paused: tr.paused.into(),
        stats_title: tr.stats_title.into(),
    }
}

/// Places segment labels above the seek bar anchored to their own spans without overlapping.
/// When adjacent segments are too crowded to keep both labels over their bars, the longer
/// segment keeps its label and the crowded neighbor hides its text (keeping its bar marker).
fn layout_spans(
    segments: &[crate::playback::Segment],
    duration: f64,
    bar_width: f32,
    label_of: impl Fn(crate::playback::SegmentKind) -> String,
) -> Vec<Span> {
    if duration <= 0.0 || bar_width <= 0.0 || segments.is_empty() {
        return Vec::new();
    }
    const LABEL_GAP: f32 = 10.0;
    const MAX_NUDGE: f32 = 14.0;
    let fraction = |seconds: f64| (seconds / duration).clamp(0.0, 1.0) as f32;
    let mut spans: Vec<Span> = segments
        .iter()
        .map(|segment| Span {
            start: fraction(segment.start),
            end: fraction(segment.end),
            label: label_of(segment.kind).into(),
            label_x: 0.0,
        })
        .collect();
    let widths: Vec<f32> = spans.iter().map(|span| span_label_width(&span.label)).collect();

    // Place longer segments first so prominent ranges (like Intro/Credits) stay anchored
    // instead of being pushed off their bars by tiny trailing segments (like a short Preview).
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by(|&a, &b| {
        let len_a = spans[a].end - spans[a].start;
        let len_b = spans[b].end - spans[b].start;
        len_b.total_cmp(&len_a).then_with(|| a.cmp(&b))
    });

    let mut placed: Vec<(f32, f32)> = Vec::new();
    let fits = |x: f32, w: f32, placed: &[(f32, f32)]| -> bool {
        x >= 0.0
            && x + w <= bar_width + 0.5
            && placed.iter().all(|&(l, r)| x + w + LABEL_GAP <= l || x >= r + LABEL_GAP)
    };

    for i in order {
        let start_px = spans[i].start * bar_width;
        let end_px = spans[i].end * bar_width;
        let w = widths[i];
        let max_x = (bar_width - w).max(0.0);
        let ideal = start_px.clamp(0.0, max_x);

        let chosen = if fits(ideal, w, &placed) {
            Some(ideal)
        } else {
            // Try a small nudge that keeps the label anchored over its own bar.
            let mut best: Option<f32> = None;
            let mut consider = |candidate: f32| {
                let x = candidate.clamp(0.0, max_x);
                let anchored = x <= end_px - 4.0 && x + w >= start_px + 4.0 && (x - ideal).abs() <= MAX_NUDGE;
                if anchored && fits(x, w, &placed) && best.is_none_or(|b| (x - ideal).abs() < (b - ideal).abs()) {
                    best = Some(x);
                }
            };
            for &(l, r) in &placed {
                consider(l - LABEL_GAP - w);
                consider(r + LABEL_GAP);
            }
            best
        };

        if let Some(x) = chosen {
            spans[i].label_x = x;
            placed.push((x, x + w));
        } else {
            spans[i].label = SharedString::new();
            spans[i].label_x = ideal;
        }
    }
    spans
}

/// Estimated width of a 15px semibold segment label.
fn span_label_width(text: &str) -> f32 {
    let width: f32 = text
        .chars()
        .map(|c| match c {
            c if c as u32 >= 0x1100 => 15.0,
            'i' | 'l' | 'I' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' => 4.2,
            'f' | 'j' | 'r' | 't' | ' ' => 5.4,
            'm' | 'w' | 'M' | 'W' => 11.2,
            c if c.is_uppercase() => 9.5,
            _ => 7.8,
        })
        .sum();
    width.ceil() + 4.0
}

/// An estimate, for scrolling text whose layout is only known to the toolkit.
fn text_width(text: &str) -> f32 {
    text.chars().map(|c| if c as u32 >= 0x1100 { 18.0 } else { 9.3 }).sum()
}

/// The offset that centres one of several widths, without leaving the ends.
fn centred(widths: &[f32], selected: usize, view: f32) -> f32 {
    let before: f32 = widths.iter().take(selected).sum();
    let width = widths.get(selected).copied().unwrap_or(0.0);
    (before + (width - view) / 2.0).clamp(0.0, (widths.iter().sum::<f32>() - view).max(0.0))
}

/// The smallest server-side size that covers `width` pixels.
fn fit_url(url: &str, width: u32) -> String {
    const SIZES: [u32; 3] = [640, 1280, 1920];
    let wanted = SIZES.into_iter().find(|&size| size >= width).unwrap_or(SIZES[2]);
    match SIZES.map(|size| format!("maxWidth={size}&")).iter().find(|text| url.contains(*text)) {
        Some(current) => url.replacen(current, &format!("maxWidth={wanted}&"), 1),
        None => url.to_string(),
    }
}

/// A landscape picture for a title.
fn still(item: &Item) -> &Artwork {
    if (item.image_aspect > 1.0 && !item.poster.url.is_empty()) || item.backdrop.url.is_empty() {
        &item.poster
    } else {
        &item.backdrop
    }
}

fn blank_card(index: usize) -> Card {
    Card { index: index as i32, blank: true, ..Card::default() }
}

fn card_size(shape: Shape) -> (f32, f32) {
    match shape {
        Shape::Wide => (277.0, 156.0),
        Shape::Poster => (156.0, 234.0),
        Shape::Grid => (144.0, 216.0),
        Shape::Person => (132.0, 132.0),
        Shape::Tabs => (0.0, 40.0),
    }
}

/// Heading, picture, and caption.
fn strip_height(shape: Shape, heading: bool) -> f32 {
    card_size(shape).1 + 56.0 + if heading { 42.0 } else { 0.0 }
}

/// A horizontally scrolling line of equal cards.
struct Strip {
    pitch: f32,
    width: f32,
    offset: f32,
}

impl Strip {
    fn new(shape: Shape, width: f32, offset: f32) -> Strip {
        Strip { pitch: card_size(shape).0 + GAP, width, offset }
    }

    /// The offset that shows the selected card, and the start of the one after it.
    fn follow(&self, selected: usize, count: usize) -> f32 {
        let view = self.width - 2.0 * MARGIN;
        let last = (count as f32 * self.pitch - GAP - view).max(0.0);
        // Whole cards, so that the first one lines up with the page.
        let hidden = (selected as f32 + 2.0 - view / self.pitch).ceil().clamp(0.0, selected as f32);
        (hidden * self.pitch).min(last)
    }

    /// The cards on screen, and two more on each side for scrolling.
    fn visible(&self, count: usize) -> Range<usize> {
        let first = (((self.offset - MARGIN) / self.pitch).floor().max(0.0) as usize).saturating_sub(2);
        let shown = (self.width / self.pitch).ceil() as usize + 5;
        first..(first + shown).min(count).max(first)
    }
}

/// Orders a moving range so that each item keeps its place in the list while visible.
/// Only the cards that scroll in replace the ones that scrolled out.
fn ring(range: Range<usize>, count: usize) -> Vec<usize> {
    let size = range.len().min(count);
    if size == 0 {
        return Vec::new();
    }
    let mut slots = vec![0; size];
    for index in range {
        slots[index % size] = index;
    }
    slots
}

/// Scroll offset and visible titles of the library grid. Whole rows line up with the top.
fn grid_window(index: usize, columns: usize, count: usize, height: f32) -> (f32, Range<usize>) {
    let fitting = (((height + 20.0) / GRID_ROW) as usize).max(1);
    let row = index / columns;
    let first = (row + 1).saturating_sub(fitting);
    let start = first.saturating_sub(1) * columns;
    // A constant number of rows keeps cards in place while scrolling.
    let end = ((first + fitting + 2) * columns).min(count);
    (first as f32 * GRID_ROW, start.min(end)..end)
}

fn time_after(seconds: f64) -> String {
    let end = chrono::Local::now() + chrono::Duration::seconds(seconds as i64);
    end.format("%H:%M").to_string()
}

/// Text in place of missing content.
fn status(shell: &Shell, screen: Screen) -> String {
    let app = &shell.app;
    let tr = shell.tr();
    match screen {
        Screen::Connecting => tr.connecting.into(),
        Screen::Home if shell.home_rows().is_empty() && !app.busy() => tr.nothing_here.into(),
        Screen::Library if !app.busy() && shell.has_results() && shell.grid().is_empty() => {
            if shell.search.is_some() { tr.no_search_results } else { tr.no_titles_here }.into()
        }
        _ => String::new(),
    }
}

fn hints(shell: &Shell, screen: Screen) -> Vec<Hint> {
    if matches!(screen, Screen::Player | Screen::Connecting) {
        return Vec::new();
    }
    let tr = shell.tr();
    let pad = shell.gamepad;
    let hint =
        |button: &str, key: &str, label: &str| Hint { key: if pad { button } else { key }.into(), label: label.into() };
    let mut hints = vec![hint("A", "Enter", if shell.focus.zone == Zone::Letters { tr.filter } else { tr.select })];
    let on_episode = screen == Screen::Title
        && shell.focus.zone == Zone::Row
        && shell.title_rows().get(shell.focus.row) == Some(&TitleRow::Episodes);
    if on_episode {
        hints[0].label = tr.play.into();
        hints.push(hint("X", "Space", tr.details));
    }
    if shell.item_with_menu().is_some() {
        hints.insert(1, hint("A", "Enter", tr.options_hold));
    }
    match screen {
        Screen::Home | Screen::SignIn => hints.push(hint("B", "Esc", tr.exit)),
        Screen::Onboarding if shell.onboarding_step == 0 => hints.push(hint("B", "Esc", tr.exit)),
        _ => hints.push(hint("B", "Esc", tr.back)),
    }
    if shell.app.signed_in() {
        if screen != Screen::Settings && shell.search.is_none() {
            hints.push(hint("Y", "F", tr.search));
        }
        if screen != Screen::Settings {
            hints.push(hint("Menu", "F1", tr.settings));
        }
    }
    hints
}

/// Which field a text input belongs to.
pub fn field(number: i32) -> shell::Field {
    [shell::Field::Server, shell::Field::Username, shell::Field::Password, shell::Field::Search]
        [number.clamp(0, 3) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_is_sized_for_the_screen() {
        assert_eq!(interface_scale(1280.0, 800.0, 1.0, 1.0), 1.0);
        assert_eq!(interface_scale(1920.0, 1080.0, 1.0, 1.0), 1.5);
        assert_eq!(interface_scale(3840.0, 2160.0, 2.0, 1.0), 3.0);
        assert_eq!(interface_scale(800.0, 600.0, 1.0, 1.0), 1.0);
        assert_eq!(interface_scale(1280.0, 800.0, 1.0, 1.5), 1.5);
    }

    #[test]
    fn shelves_follow_the_selection_within_their_ends() {
        let strip = Strip::new(Shape::Poster, 1280.0, 0.0);
        assert_eq!(strip.follow(0, 20), 0.0);
        assert_eq!(strip.follow(4, 20), 0.0);
        assert!(strip.follow(8, 20) > 0.0);
        let last = 20.0 * 176.0 - 20.0 - 1168.0;
        assert_eq!(strip.follow(19, 20), last);
        assert_eq!(strip.follow(2, 3), 0.0);
        for (selected, offset) in (0..20).map(|n| (n, strip.follow(n, 20))) {
            let left = selected as f32 * 176.0 - offset;
            assert!(left >= 0.0 && left + 156.0 <= 1168.0, "card {selected} is cut off");
            assert!(Strip { offset, ..Strip::new(Shape::Poster, 1280.0, 0.0) }.visible(20).contains(&selected));
        }
    }

    #[test]
    fn scrolling_replaces_only_the_cards_that_left() {
        assert_eq!(ring(0..3, 3), [0, 1, 2]);
        assert_eq!(ring(4..8, 100), [4, 5, 6, 7]);
        assert_eq!(ring(5..9, 100), [8, 5, 6, 7]);
        assert_eq!(ring(0..0, 0), Vec::<usize>::new());
    }

    #[test]
    fn grid_shows_whole_rows() {
        assert_eq!(grid_window(3, 7, 100, 610.0), (0.0, 0..28));
        assert_eq!(grid_window(8, 7, 100, 610.0).0, 0.0);
        assert_eq!(grid_window(14, 7, 100, 610.0), (292.0, 0..35));
        assert_eq!(grid_window(99, 7, 100, 610.0).1.end, 100);
        assert_eq!(grid_window(0, 7, 0, 610.0), (0.0, 0..0));
        assert_eq!(grid_window(8, 7, 100, 200.0).0, 292.0);
    }

    #[test]
    fn long_tab_lists_keep_the_selected_one_in_view() {
        assert_eq!(centred(&[100.0; 3], 2, 500.0), 0.0);
        assert_eq!(centred(&[100.0; 10], 0, 500.0), 0.0);
        assert_eq!(centred(&[100.0; 10], 5, 500.0), 300.0);
        assert_eq!(centred(&[100.0; 10], 9, 500.0), 500.0);
        assert_eq!(centred(&[], 0, 500.0), 0.0);
    }

    #[test]
    fn server_scales_pictures_close_to_the_size_shown() {
        let url = "http://s/Items/1/Images/Primary?tag=t&maxWidth=1280&quality=85";
        assert!(fit_url(url, 277).contains("maxWidth=640&"));
        assert!(fit_url(url, 831).contains("maxWidth=1280&"));
        assert!(fit_url(url, 1920).contains("maxWidth=1920&"));
        assert_eq!(fit_url("http://s/x?maxWidth=96&", 44), "http://s/x?maxWidth=96&");
    }

    #[test]
    fn adjacent_timeline_markers_do_not_overlap() {
        use crate::playback::{Segment, SegmentKind};
        // Credits followed immediately by a short Preview near the end of a 24-minute episode:
        // Credits stays anchored to its bar instead of floating left into empty space.
        let segments = [
            Segment { start: 60.0, end: 150.0, kind: SegmentKind::Intro },
            Segment { start: 1320.0, end: 1410.0, kind: SegmentKind::Outro },
            Segment { start: 1410.0, end: 1445.0, kind: SegmentKind::Preview },
        ];
        let spans = layout_spans(&segments, 1445.0, 1168.0, |k| k.label().into());
        assert_eq!(spans.len(), 3);
        let visible: Vec<&Span> = spans.iter().filter(|s| !s.label.is_empty()).collect();
        assert!(visible.iter().any(|s| s.label == "Intro"));
        assert!(visible.iter().any(|s| s.label == "Credits"));
        for span in &visible {
            let start_px = span.start * 1168.0;
            let end_px = span.end * 1168.0;
            let w = span_label_width(&span.label);
            assert!(span.label_x + w >= start_px, "label detached left of its span: {span:?}");
            assert!(span.label_x <= end_px, "label detached right of its span: {span:?}");
            assert!(span.label_x + w <= 1168.5, "label overflows bar: {span:?}");
        }
        for pair in visible.windows(2) {
            let left_end = pair[0].label_x + span_label_width(&pair[0].label);
            assert!(left_end < pair[1].label_x, "labels overlap: {pair:?}");
        }

        // When Credits and Preview both have enough room, both labels appear over their bars.
        let roomy = [
            Segment { start: 60.0, end: 150.0, kind: SegmentKind::Intro },
            Segment { start: 1250.0, end: 1360.0, kind: SegmentKind::Outro },
            Segment { start: 1360.0, end: 1445.0, kind: SegmentKind::Preview },
        ];
        let roomy_spans = layout_spans(&roomy, 1445.0, 1168.0, |k| k.label().into());
        assert!(roomy_spans.iter().all(|s| !s.label.is_empty()), "roomy labels should all show: {roomy_spans:?}");

        // Very narrow bar hides crowded labels rather than overlapping them.
        let tight = layout_spans(&segments, 1445.0, 120.0, |k| k.label().into());
        let visible_tight: Vec<&Span> = tight.iter().filter(|s| !s.label.is_empty()).collect();
        for pair in visible_tight.windows(2) {
            let left_end = pair[0].label_x + span_label_width(&pair[0].label);
            assert!(left_end < pair[1].label_x, "tight labels overlap: {pair:?}");
        }
    }
}
