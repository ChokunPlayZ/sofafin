//! Browsing, playback, and session logic, independent of the interface toolkit.

use crate::http::Transport;
use crate::jellyfin::{Client, Reply};
use crate::model::{self, Item, PlayOptions, Source};
use crate::mpv::{Player, PlayerEvent};
use crate::playback::{
    self, AUTOMATIC, Method, OFF, Plan, Segment, Session, TICKS, TrackPreference, TrackSignature, encode, flag,
    integer, list, text,
};
use crate::settings::Settings;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;
use url::Url;

const FIELDS: &str = "Overview,Genres,PrimaryImageAspectRatio,ParentId,ChildCount,RecursiveItemCount";
const DETAIL_FIELDS: &str = "Overview,Genres,PrimaryImageAspectRatio,ParentId,ChildCount,RecursiveItemCount,\
                             People,Studios,Taglines,Chapters,MediaStreams,MediaSources";
const PROGRESS_INTERVAL: f64 = 10.0;
/// Automatic, original, and the offered bitrates.
pub const QUALITIES: [i64; 7] = [0, -1, 80_000_000, 40_000_000, 20_000_000, 8_000_000, 4_000_000];
pub const FILTERS: [&str; 4] = ["All", "Favorites", "Unwatched", "Watched"];
pub const SORTS: [&str; 3] = ["Name", "Recently added", "Rating"];

/// What the interface may need to react to, in the order it happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Changed,
    Shelves,
    /// Every request for the current page has finished.
    BrowsingReady,
    Details,
    NextEpisode,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf {
    /// Season ID on the detail page, otherwise empty.
    pub id: String,
    pub title: String,
    pub items: Vec<Rc<Item>>,
    pub loading: bool,
    pub error: String,
}

impl Shelf {
    fn loading(id: &str, title: impl Into<String>) -> Shelf {
        Shelf { id: id.into(), title: title.into(), loading: true, ..Shelf::default() }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detail {
    pub item: Rc<Item>,
    pub loading: bool,
    pub next_episode: Option<Rc<Item>>,
    pub seasons: Vec<Shelf>,
    pub seasons_loading: bool,
    pub seasons_error: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrickplayFrame {
    pub url: String,
    pub width: i64,
    pub height: i64,
    pub columns: i64,
    pub rows: i64,
    pub column: i64,
    pub row: i64,
}

/// One page of titles.
#[derive(Clone, Debug, Default)]
struct Page {
    title: String,
    parent: String,
    search: String,
    category: String,
    filter: &'static str,
    sort: &'static str,
    /// Limits the page to titles starting with this letter; '#' means anything before A.
    letter: Option<char>,
}

impl Page {
    fn new(title: &str) -> Page {
        Page { title: title.into(), filter: FILTERS[0], sort: SORTS[0], ..Page::default() }
    }
    fn category(category: &str) -> Page {
        Page { category: category.into(), ..Page::new(category) }
    }
}

/// Identifies what a reply answers. Generations discard replies overtaken by newer actions.
enum Tag {
    Restore { user_id: String },
    Login { server: Url, address: String, remember: bool },
    Views { generation: u64 },
    HomeShelf { generation: u64, index: usize },
    Page { generation: u64, append: bool },
    Detail { generation: u64 },
    FollowingEpisode { generation: u64 },
    Seasons { generation: u64 },
    SeasonEpisodes { generation: u64, index: usize },
    UserData { id: String, favorite: bool, value: bool },
    Theme { generation: u64 },
    PlaybackInfo { generation: u64, start_ticks: i64, mode: String, source_id: String },
    NextEpisode { generation: u64 },
    Prebuffer { generation: u64, item_id: String, mode: String },
    Segments { generation: u64 },
    Chapters { generation: u64 },
    PlaybackStopped,
    RefreshHomeShelf { generation: u64, index: usize },
}

pub struct Controller {
    pub settings: Settings,
    pub player: Player,
    theme_player: Player,
    api: Client<Tag>,
    signals: VecDeque<Signal>,
    user_id: String,
    username: String,
    profile_image: String,
    message: String,
    authenticating: bool,

    page: Page,
    history: Vec<Page>,
    shelves: Vec<Shelf>,
    libraries: Vec<Rc<Item>>,
    /// Requests outstanding for the current page or sign-in.
    pending: usize,
    generation: u64,
    loaded: usize,
    total: usize,

    detail: Option<Detail>,
    detail_generation: u64,
    updating_user_data: bool,

    theme_generation: u64,
    /// Series (or title) whose theme is playing.
    theme_context: String,
    theme_song: String,
    theme_enabled: bool,

    current: Rc<Item>,
    options: PlayOptions,
    plan: Plan,
    negotiating: bool,
    play_generation: u64,
    resume_paused: bool,
    reported_start: bool,
    reported_paused: bool,
    progress_due: Option<f64>,
    now: f64,
    segments: Vec<Segment>,
    server_segments: Vec<Segment>,
    marker_generation: u64,

    next_episode: Option<Rc<Item>>,
    next_generation: u64,
    next_cancelled: bool,
    next_plan: Plan,
    prebuffer_generation: u64,
    prebuffer_attempted: bool,
    smart_renegotiated: bool,
}

impl Controller {
    pub fn new(settings: Settings, player: Player, theme_player: Player, transport: Box<dyn Transport>) -> Controller {
        let mut controller = Controller {
            api: Client::new(settings.get("deviceId"), transport),
            authenticating: !settings.get("accessToken").is_empty() && !settings.get("userId").is_empty(),
            theme_enabled: settings.theme_songs(),
            settings,
            player,
            theme_player,
            signals: VecDeque::new(),
            user_id: String::new(),
            username: String::new(),
            profile_image: String::new(),
            message: String::new(),
            page: Page::new("Home"),
            history: Vec::new(),
            shelves: Vec::new(),
            libraries: Vec::new(),
            pending: 0,
            generation: 0,
            loaded: 0,
            total: 0,
            detail: None,
            detail_generation: 0,
            updating_user_data: false,
            theme_generation: 0,
            theme_context: String::new(),
            theme_song: String::new(),
            current: Rc::default(),
            options: PlayOptions::default(),
            plan: Plan::default(),
            negotiating: false,
            play_generation: 0,
            resume_paused: false,
            reported_start: false,
            reported_paused: false,
            progress_due: None,
            now: 0.0,
            segments: Vec::new(),
            server_segments: Vec::new(),
            marker_generation: 0,
            next_episode: None,
            next_generation: 0,
            next_cancelled: false,
            next_plan: Plan::default(),
            prebuffer_generation: 0,
            prebuffer_attempted: false,
            smart_renegotiated: false,
        };
        let volume = controller.settings.theme_song_volume();
        controller.theme_player.set_volume(volume);
        controller
    }

    pub fn signed_in(&self) -> bool {
        !self.user_id.is_empty()
    }
    pub fn authenticating(&self) -> bool {
        self.authenticating
    }
    pub fn busy(&self) -> bool {
        self.pending > 0 || self.negotiating
    }
    pub fn playback_pending(&self) -> bool {
        self.negotiating
    }
    pub fn username(&self) -> &str {
        &self.username
    }
    pub fn profile_image(&self) -> &str {
        &self.profile_image
    }
    pub fn title(&self) -> &str {
        &self.page.title
    }
    pub fn shelves(&self) -> &[Shelf] {
        &self.shelves
    }
    pub fn libraries(&self) -> &[Rc<Item>] {
        &self.libraries
    }
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn current_item(&self) -> &Item {
        &self.current
    }
    pub fn play_method(&self) -> Option<Method> {
        self.plan.method
    }
    pub fn current_source(&self) -> Source {
        Source::new(&self.plan.source)
    }
    pub fn options(&self) -> &PlayOptions {
        &self.options
    }
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }
    pub fn next_episode(&self) -> Option<&Rc<Item>> {
        self.next_episode.as_ref()
    }
    pub fn autoplay_next(&self) -> bool {
        self.next_episode.is_some() && !self.next_cancelled
    }
    pub fn total(&self) -> usize {
        self.total
    }
    pub fn searching(&self) -> bool {
        !self.page.search.is_empty()
    }
    /// Which library is open, when the page was opened from the top level.
    pub fn library(&self) -> &str {
        self.history.get(1).map_or(&self.page.parent, |page| &page.parent)
    }
    pub fn has_more(&self) -> bool {
        self.loaded < self.total
    }
    pub fn can_go_back(&self) -> bool {
        !self.history.is_empty()
    }
    pub fn detail(&self) -> Option<&Detail> {
        self.detail.as_ref()
    }
    pub fn updating_user_data(&self) -> bool {
        self.updating_user_data
    }
    pub fn filter(&self) -> &str {
        self.page.filter
    }
    pub fn sort(&self) -> &str {
        self.page.sort
    }
    pub fn can_filter(&self) -> bool {
        self.signed_in() && self.page.category != "Home"
    }

    /// The next thing the interface may need to react to.
    pub fn next_signal(&mut self) -> Option<Signal> {
        self.signals.pop_front()
    }

    fn emit(&mut self, signal: Signal) {
        if self.signals.back() != Some(&signal) {
            self.signals.push_back(signal);
        }
    }

    /// Handles finished requests, playback events, and timers. `now` is in seconds.
    pub fn tick(&mut self, now: f64) {
        self.now = now;
        while let Some(event) = self.player.poll() {
            self.player_event(event);
        }
        // A missing or unplayable theme never interrupts browsing.
        while self.theme_player.poll().is_some() {}
        while let Some(reply) = self.api.poll() {
            self.reply(reply);
        }
        if self.progress_due.is_some_and(|due| now >= due) {
            self.progress_due = Some(now + PROGRESS_INTERVAL);
            self.report_progress("TimeUpdate");
        }
    }

    /// Ends the session and gives the final reports a bounded time to leave.
    pub fn shut_down(&mut self) {
        self.stop_playback_inner(false);
        self.api.flush(Duration::from_secs(5));
    }

    fn reply(&mut self, reply: Reply<Tag>) {
        let status = reply.status;
        if let Some(tag) = reply.tag {
            self.handle(tag, &reply.result, reply.error);
        }
        if status == 401 && !self.api.token().is_empty() {
            self.logout();
            self.notify("Your session expired. Sign in again.");
        }
    }

    fn handle(&mut self, tag: Tag, result: &Value, error: String) {
        match tag {
            Tag::Restore { user_id } => self.restored(user_id, result, error),
            Tag::Login { server, address, remember } => self.logged_in(server, &address, remember, result, error),
            Tag::Views { generation } if generation == self.generation => self.views_loaded(result, error),
            Tag::HomeShelf { generation, index } if generation == self.generation => {
                self.shelves[index].items = self.items(result);
                self.shelves[index].loading = false;
                self.home_request_done(error);
            }
            Tag::Page { generation, append } if generation == self.generation => {
                self.page_loaded(append, result, error)
            }
            Tag::Detail { generation } if generation == self.detail_generation => self.detail_loaded(result, error),
            Tag::FollowingEpisode { generation } if generation == self.detail_generation && error.is_empty() => {
                let following = self.items(result).into_iter().nth(1);
                if let Some(detail) = &mut self.detail {
                    detail.next_episode = following;
                }
                self.emit(Signal::Details);
            }
            Tag::Seasons { generation } if generation == self.detail_generation => self.seasons_loaded(result, error),
            Tag::SeasonEpisodes { generation, index } if generation == self.detail_generation => {
                let items = if error.is_empty() { self.items(result) } else { Vec::new() };
                if let Some(detail) = &mut self.detail {
                    let season = &mut detail.seasons[index];
                    season.items = items;
                    season.error = error;
                    season.loading = false;
                    detail.seasons_loading = detail.seasons.iter().any(|season| season.loading);
                }
                self.emit(Signal::Details);
            }
            Tag::UserData { id, favorite, value } => self.user_data_changed(&id, favorite, value, result, error),
            Tag::Theme { generation } if generation == self.theme_generation => self.theme_loaded(result, &error),
            Tag::PlaybackInfo { generation, start_ticks, mode, source_id } if generation == self.play_generation => {
                self.negotiated(start_ticks, &mode, &source_id, result, error);
            }
            Tag::NextEpisode { generation } if generation == self.next_generation && error.is_empty() => {
                self.next_episode_loaded(result);
            }
            Tag::Prebuffer { generation, item_id, mode } => {
                self.prebuffer_negotiated(generation == self.prebuffer_generation, &item_id, &mode, result, &error);
            }
            Tag::Segments { generation } if generation == self.marker_generation => {
                // Segment providers are optional, including on servers predating this API.
                self.server_segments = if error.is_empty() { playback::segments(result) } else { Vec::new() };
                self.refresh_segments();
            }
            Tag::Chapters { generation }
                if generation == self.marker_generation
                    && error.is_empty()
                    && text(result, "Id") == self.current.id
                    && result["Chapters"].is_array() =>
            {
                let chapters = model::chapters(result, &self.api.images());
                Rc::make_mut(&mut self.current).chapters = chapters;
                self.refresh_segments();
            }
            Tag::PlaybackStopped => {
                if !error.is_empty() {
                    eprintln!("Sofafin: Could not report playback stop: {error}");
                }
            }
            Tag::RefreshHomeShelf { generation, index }
                if generation == self.generation && error.is_empty() && index < self.shelves.len() =>
            {
                self.shelves[index].items = self.items(result);
                self.shelves[index].loading = false;
                self.emit(Signal::Shelves);
                self.emit(Signal::Changed);
            }
            _ => {}
        }
    }

    // Session

    pub fn start(&mut self) {
        let (token, user_id) = (self.settings.get("accessToken").to_string(), self.settings.get("userId").to_string());
        self.authenticating = !token.is_empty() && !user_id.is_empty();
        if self.authenticating {
            self.api.configure(Url::parse(self.settings.get("server")).ok(), &token);
            self.pending = 1;
            self.api.get("Users/Me", &[], Tag::Restore { user_id });
        }
        self.emit(Signal::Changed);
    }

    fn restored(&mut self, user_id: String, user: &Value, error: String) {
        self.pending = 0;
        self.authenticating = false;
        if !error.is_empty() {
            return self.notify(&error);
        }
        self.user_id = user["Id"].as_str().map_or(user_id, String::from);
        self.username = user["Name"].as_str().unwrap_or(self.settings.get("username")).to_string();
        self.profile_image = self.api.images().user(&self.user_id, text(user, "PrimaryImageTag"));
        self.home("Home");
    }

    pub fn login(&mut self, address: &str, username: &str, password: &str, remember: bool) {
        if self.busy() {
            return;
        }
        let (address, username) = (address.trim(), username.trim());
        let server = Url::parse(address).ok().filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        });
        let Some(server) = server else {
            return self.notify(
                "Enter a full server address, such as http://192.168.1.10:8096 or https://media.example.com/jellyfin.",
            );
        };
        if username.is_empty() {
            return self.notify("Enter your Jellyfin username.");
        }
        self.api.configure(Some(server.clone()), "");
        self.pending = 1;
        self.authenticating = true;
        self.message.clear();
        let body = json!({ "Username": username, "Pw": password });
        let tag = Tag::Login { server, address: address.into(), remember };
        self.api.post("Users/AuthenticateByName", &body, Some(tag));
        self.emit(Signal::Changed);
    }

    fn logged_in(&mut self, server: Url, address: &str, remember: bool, result: &Value, error: String) {
        self.pending = 0;
        self.authenticating = false;
        if !error.is_empty() {
            return self.notify(&error);
        }
        let (user, token) = (&result["User"], text(result, "AccessToken"));
        if token.is_empty() || text(user, "Id").is_empty() {
            return self.notify("The server did not return a valid session.");
        }
        self.api.configure(Some(server), token);
        self.user_id = text(user, "Id").to_string();
        self.username = text(user, "Name").to_string();
        self.profile_image = self.api.images().user(&self.user_id, text(user, "PrimaryImageTag"));
        self.settings.put("server", address);
        self.settings.put("username", &self.username);
        self.settings.clear_session();
        if remember {
            self.settings.put("accessToken", token);
            self.settings.put("userId", &self.user_id);
        }
        self.home("Home");
    }

    pub fn logout(&mut self) {
        self.stop_playback();
        self.api.post("Sessions/Logout", &json!({}), None);
        self.close_details();
        self.authenticating = false;
        self.updating_user_data = false;
        self.generation += 1;
        self.pending = 0;
        self.user_id.clear();
        self.username.clear();
        self.profile_image.clear();
        self.shelves.clear();
        self.libraries.clear();
        self.history.clear();
        self.settings.clear_session();
        self.api.configure(None, "");
        self.emit(Signal::Shelves);
        self.emit(Signal::Changed);
    }

    pub fn notify(&mut self, message: &str) {
        self.message = message.to_string();
        self.emit(Signal::Changed);
    }

    pub fn clear_message(&mut self) {
        self.notify("");
    }

    /// Applies preferences that affect sound already playing.
    pub fn settings_changed(&mut self) {
        self.theme_player.set_volume(self.settings.theme_song_volume());
        if self.theme_enabled != self.settings.theme_songs() {
            self.theme_enabled = !self.theme_enabled;
            self.stop_theme();
            if self.theme_enabled && self.detail.as_ref().is_some_and(|detail| !detail.loading) {
                self.fetch_theme();
            }
        }
        self.emit(Signal::Changed);
    }

    // Browsing

    fn items(&self, response: &Value) -> Vec<Rc<Item>> {
        let images = self.api.images();
        list(response, "Items").iter().map(|item| Rc::new(Item::from_json(item, &images))).collect()
    }

    pub fn home(&mut self, category: &str) {
        self.load_home(category, false);
    }

    fn load_home(&mut self, category: &str, ordered: bool) {
        if !self.signed_in() {
            return;
        }
        self.stop_theme();
        self.history.clear();
        self.message.clear();
        self.show_page(Page::category(category));
        if category != "Home" {
            return self.fetch_page(false);
        }
        self.shelves = vec![Shelf::loading("", "Continue watching"), Shelf::loading("", "Up next")];
        self.pending = 3;
        let generation = self.generation;
        self.emit(Signal::Shelves);
        self.emit(Signal::Changed);
        self.api.get(&format!("Users/{}/Views", self.user_id), &[], Tag::Views { generation });
        let resume_path = format!("Users/{}/Items/Resume", self.user_id);
        let resume_query = [("Limit", "20"), ("IsMissing", "false"), ("Fields", FIELDS), ("MediaTypes", "Video")];
        let next_query =
            [("UserId", self.user_id.as_str()), ("Limit", "20"), ("IsMissing", "false"), ("Fields", FIELDS)];
        if ordered {
            self.api.get_ordered(&resume_path, &resume_query, Tag::HomeShelf { generation, index: 0 });
            self.api.get_ordered("Shows/NextUp", &next_query, Tag::HomeShelf { generation, index: 1 });
        } else {
            self.api.get(&resume_path, &resume_query, Tag::HomeShelf { generation, index: 0 });
            self.api.get("Shows/NextUp", &next_query, Tag::HomeShelf { generation, index: 1 });
        }
    }

    /// Quietly refreshes Continue watching and Up next strictly after `Playing/Stopped`.
    fn refresh_home_progress(&mut self) {
        if !self.signed_in() || self.page.category != "Home" || self.shelves.len() < 2 {
            return;
        }
        let generation = self.generation;
        let resume_path = format!("Users/{}/Items/Resume", self.user_id);
        let resume_query = [("Limit", "20"), ("IsMissing", "false"), ("Fields", FIELDS), ("MediaTypes", "Video")];
        let next_query =
            [("UserId", self.user_id.as_str()), ("Limit", "20"), ("IsMissing", "false"), ("Fields", FIELDS)];
        self.api.get_ordered(&resume_path, &resume_query, Tag::RefreshHomeShelf { generation, index: 0 });
        self.api.get_ordered("Shows/NextUp", &next_query, Tag::RefreshHomeShelf { generation, index: 1 });
    }

    fn views_loaded(&mut self, result: &Value, error: String) {
        const SUPPORTED: [&str; 6] = ["", "movies", "tvshows", "homevideos", "musicvideos", "boxsets"];
        self.libraries = self.items(result);
        self.libraries.retain(|library| SUPPORTED.contains(&library.collection_type.as_str()));
        for library in &self.libraries {
            let index = self.shelves.len();
            self.shelves.push(Shelf::loading("", format!("Recently added · {}", library.title)));
            self.pending += 1;
            let types = match library.collection_type.as_str() {
                "tvshows" => "Series",
                "movies" => "Movie",
                _ => "Movie,Series,Video,MusicVideo",
            };
            self.api.get(
                &format!("Users/{}/Items", self.user_id),
                &[
                    ("ParentId", &library.id),
                    ("Recursive", "true"),
                    ("IncludeItemTypes", types),
                    ("SortBy", "DateCreated"),
                    ("SortOrder", "Descending"),
                    ("Limit", "24"),
                    ("Fields", FIELDS),
                ],
                Tag::HomeShelf { generation: self.generation, index },
            );
        }
        self.home_request_done(error);
    }

    fn home_request_done(&mut self, error: String) {
        self.pending -= 1;
        if !error.is_empty() {
            self.message = error;
        }
        self.emit(Signal::Shelves);
        self.emit(Signal::Changed);
        if self.pending == 0 {
            self.emit(Signal::BrowsingReady);
        }
    }

    pub fn open(&mut self, item: &Item) {
        if !item.folder {
            return;
        }
        match item.kind.as_str() {
            "Series" => return self.show_details(item),
            "Season" => return self.open_series(item),
            _ => {}
        }
        self.stop_theme();
        self.history.push(self.page.clone());
        self.show_page(Page { parent: item.id.clone(), ..Page::new(&item.title) });
        self.fetch_page(false);
    }

    pub fn open_library(&mut self, item: &Item) {
        if !self.signed_in() || !item.folder {
            return;
        }
        self.history.clear();
        self.page = Page::category("Home");
        self.open(item);
    }

    pub fn back(&mut self) {
        match self.history.pop() {
            Some(page) if page.category != "Home" => {
                self.show_page(page);
                self.fetch_page(false);
            }
            _ => self.home("Home"),
        }
    }

    pub fn search(&mut self, query: &str) {
        let query = query.trim();
        if query.is_empty() || !self.signed_in() {
            return;
        }
        self.stop_theme();
        self.history.clear();
        self.show_page(Page { search: query.into(), ..Page::new(&format!("Results for “{query}”")) });
        self.fetch_page(false);
    }

    pub fn load_more(&mut self) {
        if !self.busy() && self.has_more() {
            self.fetch_page(true);
        }
    }

    pub fn set_filter(&mut self, filter: &str) {
        if let Some(filter) = FILTERS.into_iter().find(|&f| f == filter && self.can_filter()) {
            self.show_page(Page { filter, ..self.page.clone() });
            self.fetch_page(false);
        }
    }

    pub fn set_sort(&mut self, sort: &str) {
        if let Some(sort) = SORTS.into_iter().find(|&s| s == sort && self.can_filter()) {
            self.show_page(Page { sort, letter: None, ..self.page.clone() });
            self.fetch_page(false);
        }
    }

    pub fn letter(&self) -> Option<char> {
        self.page.letter
    }

    pub fn set_letter(&mut self, letter: Option<char>) {
        if self.can_filter() {
            self.show_page(Page { letter, ..self.page.clone() });
            self.fetch_page(false);
        }
    }

    /// Makes a page current and ignores replies for the previous one.
    fn show_page(&mut self, page: Page) {
        self.generation += 1;
        self.page = page;
        self.loaded = 0;
        self.total = 0;
    }

    fn fetch_page(&mut self, append: bool) {
        self.pending = 1;
        if !append {
            self.shelves = vec![Shelf::loading("", &self.page.title)];
            self.emit(Signal::Shelves);
        }
        let page = &self.page;
        let start = self.loaded.to_string();
        let (sort, order) = match page.sort {
            "Recently added" => ("DateCreated", "Descending"),
            "Rating" => ("CommunityRating", "Descending"),
            _ => ("SortName", "Ascending"),
        };
        let mut query = vec![
            ("Fields", FIELDS),
            ("Limit", "60"),
            ("StartIndex", &start),
            ("IsMissing", "false"),
            ("SortBy", sort),
            ("SortOrder", order),
        ];
        if page.parent.is_empty() {
            query.push(("Recursive", "true"));
            query.push((
                "IncludeItemTypes",
                match page.category.as_str() {
                    "Movies" => "Movie",
                    "Shows" => "Series",
                    _ => "Movie,Series,Episode",
                },
            ));
        } else {
            query.push(("ParentId", &page.parent));
            query.push(("Recursive", "false"));
        }
        if !page.search.is_empty() {
            query.push(("SearchTerm", &page.search));
        }
        match page.filter {
            "Favorites" => query.push(("Filters", "IsFavorite")),
            "Unwatched" => query.push(("IsPlayed", "false")),
            "Watched" => query.push(("IsPlayed", "true")),
            _ => {}
        }
        let letter = page.letter.map(String::from).unwrap_or_default();
        match page.letter {
            Some('#') => query.push(("NameLessThan", "A")),
            Some(_) => query.push(("NameStartsWith", &letter)),
            None => {}
        }
        let tag = Tag::Page { generation: self.generation, append };
        self.api.get(&format!("Users/{}/Items", self.user_id), &query, tag);
        self.emit(Signal::Changed);
    }

    fn page_loaded(&mut self, append: bool, result: &Value, error: String) {
        self.pending = 0;
        self.shelves[0].loading = false;
        self.emit(Signal::Shelves);
        if !error.is_empty() {
            return self.notify(&error);
        }
        let items = self.items(result);
        self.loaded += items.len();
        let total = integer(result, "TotalRecordCount").and_then(|n| usize::try_from(n).ok());
        // An empty page ends the list, whatever the server claims.
        self.total = if items.is_empty() { self.loaded } else { total.unwrap_or(self.loaded) };
        if !append {
            self.shelves[0].items.clear();
        }
        self.shelves[0].items.extend(items);
        self.emit(Signal::Changed);
        self.emit(Signal::BrowsingReady);
    }

    // Details

    pub fn show_details(&mut self, item: &Item) {
        if !self.signed_in() || item.id.is_empty() {
            return;
        }
        // Invalidate old requests without interrupting the inherited series theme.
        self.theme_generation += 1;
        if !self.theme_context.is_empty() && self.theme_context != theme_context(item) {
            self.stop_theme();
        }
        self.detail_generation += 1;
        self.detail = Some(Detail { item: Rc::new(item.clone()), loading: true, ..Detail::default() });
        self.emit(Signal::Details);
        let path = format!("Users/{}/Items/{}", self.user_id, encode(&item.id));
        self.api.get(&path, &[("Fields", DETAIL_FIELDS)], Tag::Detail { generation: self.detail_generation });
    }

    fn detail_loaded(&mut self, result: &Value, error: String) {
        let images = self.api.images();
        let Some(detail) = &mut self.detail else { return };
        detail.loading = false;
        if !error.is_empty() {
            self.stop_theme();
            self.emit(Signal::Details);
            return self.notify(&error);
        }
        if text(result, "Id") != detail.item.id {
            self.emit(Signal::Details);
            return self.notify("The server did not return the requested title.");
        }
        let item = Rc::new(Item::from_json(result, &images));
        detail.item = item.clone();
        detail.seasons_loading = item.is_series();
        self.emit(Signal::Details);
        self.fetch_theme();
        let generation = self.detail_generation;
        if item.is_series() {
            self.api.get(
                &format!("Shows/{}/Seasons", encode(&item.id)),
                &[("UserId", &self.user_id), ("Fields", FIELDS), ("IsMissing", "false")],
                Tag::Seasons { generation },
            );
        } else if item.is_episode() && !item.series_id.is_empty() {
            self.fetch_following(&item, Tag::FollowingEpisode { generation });
        }
    }

    /// Requests an episode and the one after it.
    fn fetch_following(&mut self, episode: &Item, tag: Tag) {
        self.api.get(
            &format!("Shows/{}/Episodes", encode(&episode.series_id)),
            &[
                ("UserId", &self.user_id),
                ("StartItemId", &episode.id),
                ("Limit", "2"),
                ("Fields", FIELDS),
                ("IsMissing", "false"),
            ],
            tag,
        );
    }

    fn seasons_loaded(&mut self, result: &Value, error: String) {
        let seasons: Vec<Shelf> = list(result, "Items")
            .iter()
            .filter(|season| !text(season, "Id").is_empty())
            .map(|season| Shelf::loading(text(season, "Id"), text(season, "Name")))
            .collect();
        let Some(detail) = &mut self.detail else { return };
        detail.seasons_loading = error.is_empty() && !seasons.is_empty();
        detail.seasons_error = error;
        if detail.seasons_loading {
            for (index, season) in seasons.iter().enumerate() {
                self.api.get(
                    &format!("Shows/{}/Episodes", encode(&detail.item.id)),
                    &[("UserId", &self.user_id), ("SeasonId", &season.id), ("Fields", FIELDS), ("IsMissing", "false")],
                    Tag::SeasonEpisodes { generation: self.detail_generation, index },
                );
            }
            detail.seasons = seasons;
        }
        self.emit(Signal::Details);
    }

    pub fn close_details(&mut self) {
        self.stop_theme();
        self.detail_generation += 1;
        self.detail = None;
        self.emit(Signal::Details);
    }

    /// Opens the series an episode or season belongs to.
    pub fn open_series(&mut self, item: &Item) {
        if !item.series_id.is_empty() {
            self.show_details(&Item::series(&item.series_id, &item.series_name));
        }
    }

    pub fn set_favorite(&mut self, id: &str, favorite: bool) {
        self.change_user_data(id, favorite, true);
    }
    pub fn set_played(&mut self, id: &str, played: bool) {
        self.change_user_data(id, played, false);
    }

    fn change_user_data(&mut self, id: &str, value: bool, favorite: bool) {
        if !self.signed_in() || id.is_empty() || self.updating_user_data {
            return;
        }
        self.updating_user_data = true;
        self.emit(Signal::Details);
        let kind = if favorite { "FavoriteItems" } else { "PlayedItems" };
        let path = format!("Users/{}/{kind}/{}", self.user_id, encode(id));
        let tag = Some(Tag::UserData { id: id.into(), favorite, value });
        match (favorite, value) {
            (true, true) => self.api.post(&path, &json!({}), tag),
            (true, false) => self.api.delete(&path, &[], tag),
            // Played-state changes share the ordered lane with playback stop reports and home refreshes.
            (false, true) => self.api.post_ordered(&path, &json!({}), tag),
            (false, false) => self.api.delete_ordered(&path, &[], tag),
        }
    }

    fn user_data_changed(&mut self, id: &str, favorite: bool, value: bool, data: &Value, error: String) {
        self.updating_user_data = false;
        self.emit(Signal::Details);
        if !error.is_empty() {
            return self.notify(&error);
        }
        // Some compatible servers return 204. Apply the confirmed action in that case.
        let mut new_favorite = data["IsFavorite"].as_bool();
        // Not from the answer: the server calls a series without episodes played, whatever changed.
        let played = (!favorite).then_some(value);
        let mut position = data["PlaybackPositionTicks"].as_f64();
        if favorite {
            new_favorite = new_favorite.or(Some(value));
        } else {
            position = position.or(Some(0.0));
        }
        self.update_items(id, |item| {
            item.favorite = new_favorite.unwrap_or(item.favorite);
            item.played = played.unwrap_or(item.played);
            if let Some(ticks) = position {
                item.set_position(ticks);
            }
        });
        if !favorite {
            self.prune_continue_watching(id, played == Some(true));
            self.refresh_home_progress();
        }
    }

    /// Removes items that are no longer resumable from Home's Continue watching shelf right away.
    fn prune_continue_watching(&mut self, id: &str, watched: bool) {
        if self.page.category != "Home" {
            return;
        }
        let Some(resume) = self.shelves.first_mut() else { return };
        let before = resume.items.len();
        resume.items.retain(|item| {
            if item.id == id {
                !item.played && item.progress > 0.0
            } else {
                !(watched && (item.series_id == id || item.season_id == id))
            }
        });
        if resume.items.len() != before {
            self.emit(Signal::Shelves);
            self.emit(Signal::Changed);
        }
    }

    /// Changes every copy of a title currently shown.
    fn update_items(&mut self, id: &str, change: impl Fn(&mut Item)) {
        let update = |item: &mut Rc<Item>| {
            if item.id == id {
                change(Rc::make_mut(item));
            }
        };
        update(&mut self.current);
        if let Some(detail) = &mut self.detail {
            update(&mut detail.item);
            detail.next_episode.iter_mut().for_each(update);
            detail.seasons.iter_mut().flat_map(|season| &mut season.items).for_each(update);
        }
        self.shelves.iter_mut().flat_map(|shelf| &mut shelf.items).for_each(update);
        self.emit(Signal::Shelves);
        self.emit(Signal::Changed);
    }

    // Theme songs

    fn stop_theme(&mut self) {
        self.theme_generation += 1;
        self.theme_context.clear();
        self.theme_song.clear();
        self.theme_player.stop();
    }

    fn theme_allowed(&self) -> bool {
        self.signed_in() && self.settings.theme_songs() && !self.player.active() && !self.negotiating
    }

    fn fetch_theme(&mut self) {
        let Some(detail) = self.detail.as_ref().filter(|_| self.theme_allowed()) else { return };
        self.theme_generation += 1;
        self.api.get(
            &format!("Items/{}/ThemeSongs", encode(&detail.item.id)),
            &[("UserId", &self.user_id), ("InheritFromParent", "true")],
            Tag::Theme { generation: self.theme_generation },
        );
    }

    fn theme_loaded(&mut self, result: &Value, error: &str) {
        if !self.theme_allowed() {
            return;
        }
        let song = list(result, "Items").first().map_or("", |song| text(song, "Id"));
        let (Some(detail), Some(server), false, true) =
            (&self.detail, self.api.server(), song.is_empty(), error.is_empty())
        else {
            return self.stop_theme();
        };
        self.theme_context = theme_context(&detail.item).to_string();
        if song == self.theme_song {
            return;
        }
        self.theme_song = song.to_string();
        let mut url = playback::endpoint(server, &format!("Audio/{}/stream", encode(song)));
        url.query_pairs_mut().append_pair("static", "true").append_pair("api_key", self.api.token());
        self.theme_player.load(url, 0.0, 0.0, 0.0, false);
    }

    // Playback

    fn player_event(&mut self, event: PlayerEvent) {
        match event {
            PlayerEvent::Changed => {
                if self.reported_start && self.player.active() && self.player.paused() != self.reported_paused {
                    self.reported_paused = self.player.paused();
                    self.progress_due = Some(self.now + PROGRESS_INTERVAL);
                    self.report_progress(if self.reported_paused { "Pause" } else { "Unpause" });
                }
                self.prebuffer_next();
            }
            PlayerEvent::Loaded => self.playback_loaded(),
            PlayerEvent::Ended if self.autoplay_next() => self.play_next(),
            PlayerEvent::Ended => {
                self.stop_playback_inner(false);
                if self.page.category == "Home" {
                    self.load_home("Home", true);
                }
            }
            PlayerEvent::Error(error) => {
                self.stop_playback();
                self.notify(&error);
            }
        }
        self.emit(Signal::Changed);
    }

    fn playback_loaded(&mut self) {
        if self.plan.session_id.is_empty() {
            return;
        }
        let direct = self.plan.method == Some(Method::DirectPlay);
        self.player.set_paused(self.resume_paused);
        let choice = |chosen: i64, key: &str| {
            if chosen == AUTOMATIC { integer(&self.plan.source, key).unwrap_or(AUTOMATIC) } else { chosen }
        };
        let audio = choice(self.options.audio, "DefaultAudioStreamIndex");
        let subtitle = choice(self.options.subtitle, "DefaultSubtitleStreamIndex");
        if direct {
            self.player.select_audio(playback::file_stream(&self.plan.source, audio));
            // An external file is selected when it has loaded, below. Until then, show no other.
            let in_file = playback::file_stream(&self.plan.source, subtitle);
            self.player.select_subtitle(if subtitle >= 0 && in_file < 0 { OFF } else { in_file });
        } else if subtitle == OFF {
            self.player.select_subtitle(OFF);
        }
        self.reported_start = true;
        self.reported_paused = self.player.paused();
        self.remember_series_tracks();
        self.report("Playing", None, None);
        self.progress_due = Some(self.now + PROGRESS_INTERVAL);

        let Some(server) = self.api.server() else { return };
        let subtitles = playback::tracks(&self.plan.source, "Subtitle");
        for stream in list(&self.plan.source, "MediaStreams") {
            let delivery = text(stream, "DeliveryUrl");
            if text(stream, "Type") != "Subtitle" || delivery.is_empty() || (direct && !flag(stream, "IsExternal")) {
                continue;
            }
            let Some(mut url) =
                playback::resource_url(server, delivery).filter(|url| playback::same_origin(url, server))
            else {
                continue;
            };
            let selected = integer(stream, "Index") == Some(subtitle);
            if direct || (selected && text(stream, "DeliveryMethod") != "Encode") {
                playback::authorize(&mut url, self.api.token());
                let track = subtitles.iter().find(|track| Some(track.index) == integer(stream, "Index"));
                let (title, language) = track.map_or(("", ""), |track| (track.label.as_str(), track.language.as_str()));
                self.player.add_subtitle(&url, selected, title, language);
            }
        }
    }

    pub fn play(&mut self, item: &Item, resume: bool, mut options: PlayOptions) {
        if !self.signed_in() || self.negotiating || item.folder || item.id.is_empty() {
            return;
        }
        self.smart_renegotiated = false;
        if let Some(source) = item
            .sources
            .iter()
            .find(|s| !options.source_id.is_empty() && s.id == options.source_id)
            .or(item.sources.first())
        {
            self.resolve_smart_tracks(item, source, &mut options);
        }
        self.options = options;
        self.segments.clear();
        self.server_segments.clear();
        self.reset_next_episode();
        let start = if resume { item.position_ticks as i64 } else { 0 };
        self.begin_play(Rc::new(item.clone()), start, false);
        self.fetch_markers();
        self.fetch_next_episode();
    }

    /// The playback mode and bitrate limit for the chosen quality.
    fn quality(&self) -> (String, i64) {
        match self.options.quality {
            ..0 => ("direct".into(), self.settings.bitrate()),
            0 => (self.settings.playback_mode().into(), self.settings.bitrate()),
            bitrate => ("transcode".into(), bitrate),
        }
    }

    fn begin_play(&mut self, item: Rc<Item>, start_ticks: i64, paused: bool) {
        // Streams can begin slightly before zero, but mpv counts negative starts from the end.
        let start_ticks = start_ticks.max(0);
        self.clear_prebuffer();
        self.stop_theme();
        self.negotiating = true;
        self.finish_session();
        self.player.stop();
        self.current = item;
        self.resume_paused = paused;
        self.play_generation += 1;
        self.message.clear();
        let (mode, bitrate) = self.quality();
        let mut request = playback::request(&self.user_id, &mode, bitrate, start_ticks);
        let source_id = self.options.source_id.clone();
        if !source_id.is_empty() {
            request["MediaSourceId"] = json!(source_id);
        }
        if self.options.audio >= 0 {
            request["AudioStreamIndex"] = json!(self.options.audio);
        }
        if self.options.subtitle >= OFF {
            request["SubtitleStreamIndex"] = json!(self.options.subtitle);
        }
        let tag = Tag::PlaybackInfo { generation: self.play_generation, start_ticks, mode, source_id };
        self.api.post(&format!("Items/{}/PlaybackInfo", encode(&self.current.id)), &request, Some(tag));
        self.emit(Signal::Changed);
    }

    fn negotiate(&self, response: &Value, item_id: &str, mode: &str, start_ticks: i64, source_id: &str) -> Plan {
        let Some(server) = self.api.server() else { return Plan::default() };
        let session = Session { server, device_id: self.api.device_id(), token: self.api.token() };
        playback::negotiate(response, &session, item_id, mode, start_ticks, source_id)
    }

    fn negotiated(&mut self, start_ticks: i64, mode: &str, source_id: &str, response: &Value, error: String) {
        self.negotiating = false;
        if !error.is_empty() {
            return self.notify(&error);
        }
        self.plan = self.negotiate(response, &self.current.id, mode, start_ticks, source_id);
        let Some(url) = self.plan.url.clone() else {
            let error = self.plan.error.clone();
            return self.notify(&error);
        };
        let source = Source::new(&self.plan.source);
        let item = self.current.clone();
        let mut resolved = self.options.clone();
        let matched = self.resolve_smart_tracks(&item, &source, &mut resolved);
        self.options = resolved;
        self.options.source_id = self.plan.media_source_id.clone();
        if matched && self.plan.method == Some(Method::Transcode) && !self.smart_renegotiated {
            self.smart_renegotiated = true;
            return self.begin_play(item, start_ticks, self.resume_paused);
        }
        // A transcode already starts at the requested position.
        let start = if self.plan.method == Some(Method::DirectPlay) { start_ticks as f64 / TICKS } else { 0.0 };
        self.player.load(url, start, self.plan.offset, self.current.runtime, self.settings.hardware_decoding());
        self.emit(Signal::Changed);
        self.prebuffer_next();
    }

    /// Saves a non-default audio/subtitle choice for the current series, or clears it when back to default.
    fn remember_series_tracks(&mut self) {
        if !self.current.is_episode() || self.current.series_id.is_empty() || !self.plan.valid() {
            return;
        }
        let source = Source::new(&self.plan.source);
        let audio = if self.options.audio == AUTOMATIC || self.options.audio == source.default_audio {
            None
        } else if self.options.audio >= 0 {
            TrackSignature::from_tracks(&source.audio, self.options.audio).map(TrackPreference::Match)
        } else {
            None
        };
        let subtitle = if self.options.subtitle == AUTOMATIC || self.options.subtitle == source.default_subtitle {
            None
        } else if self.options.subtitle == OFF {
            Some(TrackPreference::Off)
        } else if self.options.subtitle >= 0 {
            TrackSignature::from_tracks(&source.subtitles, self.options.subtitle).map(TrackPreference::Match)
        } else {
            None
        };
        self.settings.set_series_tracks(&self.current.series_id, audio, subtitle);
    }

    /// Matches remembered non-default series tracks onto `options` when they are still automatic.
    fn resolve_smart_tracks(&self, item: &Item, source: &Source, options: &mut PlayOptions) -> bool {
        if !self.settings.smart_tracks() || !item.is_episode() || item.series_id.is_empty() {
            return false;
        }
        let (audio_pref, sub_pref) = self.settings.series_tracks(&item.series_id);
        let mut changed = false;
        if options.audio == AUTOMATIC
            && let Some(pref) = audio_pref
            && let Some(index) = playback::match_track(&source.audio, &pref, false)
            && index != source.default_audio
        {
            options.audio = index;
            changed = true;
        }
        if options.subtitle == AUTOMATIC
            && let Some(pref) = sub_pref
            && let Some(index) = playback::match_track(&source.subtitles, &pref, true)
            && index != source.default_subtitle
        {
            options.subtitle = index;
            changed = true;
        }
        changed
    }

    fn restart_here(&mut self) {
        self.begin_play(self.current.clone(), (self.player.position() * TICKS) as i64, self.player.paused());
    }

    pub fn set_quality(&mut self, quality: i64) {
        if self.player.active() && !self.negotiating && QUALITIES.contains(&quality) {
            self.options.quality = quality;
            self.restart_here();
        }
    }

    pub fn set_audio(&mut self, index: i64) {
        if self.valid_track("Audio", index) {
            self.options.audio = index;
            self.remember_series_tracks();
            self.restart_here();
        }
    }

    pub fn set_subtitle(&mut self, index: i64) {
        if index == OFF && self.player.active() && !self.negotiating || self.valid_track("Subtitle", index) {
            self.options.subtitle = index;
            self.remember_series_tracks();
            self.restart_here();
        }
    }

    fn valid_track(&self, kind: &str, index: i64) -> bool {
        self.player.active()
            && !self.negotiating
            && (index == AUTOMATIC
                || playback::tracks(&self.plan.source, kind).iter().any(|track| track.index == index))
    }

    pub fn seek_relative(&mut self, seconds: f64) {
        if !self.player.active() || self.negotiating {
            return;
        }
        let end = (self.player.duration() - 1.0).max(0.0);
        let target = (self.player.position() + seconds).clamp(0.0, end);
        if self.plan.method == Some(Method::Transcode) {
            self.begin_play(self.current.clone(), (target * TICKS) as i64, self.player.paused());
        } else {
            self.player.seek(target);
            if self.reported_start {
                self.progress_due = Some(self.now + PROGRESS_INTERVAL);
                self.report_progress("TimeUpdate");
            }
        }
        self.emit(Signal::Changed);
    }

    pub fn skip_segment(&mut self) {
        if !self.player.active() || self.negotiating {
            return;
        }
        let Some(segment) = playback::active_segment(&self.segments, self.player.position()) else { return };
        if self.player.duration() > 0.0 && segment.end >= self.player.duration() {
            self.player.mark_completed();
            self.stop_playback();
        } else {
            self.seek_relative(segment.end - self.player.position());
        }
    }

    pub fn stop_playback(&mut self) {
        self.stop_playback_inner(true);
    }

    /// Stops playback and marks the current item watched on Jellyfin (ordered after `Playing/Stopped`).
    pub fn stop_playback_and_mark_watched(&mut self) {
        let id = self.current.id.clone();
        self.stop_playback_inner(false);
        if id.is_empty() || !self.signed_in() {
            return;
        }
        self.update_items(&id, |item| {
            item.played = true;
            item.set_position(0.0);
        });
        self.prune_continue_watching(&id, true);
        if self.updating_user_data {
            self.refresh_home_progress();
        } else {
            self.set_played(&id, true);
        }
    }

    fn stop_playback_inner(&mut self, refresh_home: bool) {
        self.play_generation += 1;
        self.marker_generation += 1;
        self.segments.clear();
        self.server_segments.clear();
        self.negotiating = false;
        self.reset_next_episode();
        let reported = self.finish_session();
        self.player.stop();
        if reported && refresh_home {
            self.refresh_home_progress();
        }
        self.emit(Signal::Changed);
    }

    fn report_progress(&mut self, event_name: &str) {
        self.report("Playing/Progress", Some(event_name), None);
    }

    fn report(&mut self, event: &str, event_name: Option<&str>, tag: Option<Tag>) {
        if self.plan.session_id.is_empty() {
            return;
        }
        let track = |chosen: i64, key: &str| {
            if chosen == AUTOMATIC { integer(&self.plan.source, key).unwrap_or(OFF) } else { chosen }
        };
        let audio_index = track(self.options.audio, "DefaultAudioStreamIndex");
        let subtitle_index = track(self.options.subtitle, "DefaultSubtitleStreamIndex");
        let position_ticks = (self.player.position().max(0.0) * TICKS).round() as i64;
        let mut body = json!({
            "ItemId": self.current.id,
            "MediaSourceId": self.plan.media_source_id,
            "PlaySessionId": self.plan.session_id,
            "PlayMethod": self.plan.method.map_or("", Method::name),
            "PositionTicks": position_ticks,
            "IsPaused": self.player.paused(),
            "SubtitleStreamIndex": subtitle_index,
            "CanSeek": true,
            "VolumeLevel": 100,
            "IsMuted": false,
        });
        if audio_index >= 0 {
            body["AudioStreamIndex"] = json!(audio_index);
        }
        if let Some(name) = event_name {
            body["EventName"] = json!(name);
        }
        if event == "Playing/Stopped" {
            body["Failed"] = json!(false);
        }
        self.api.post(&format!("Sessions/{event}"), &body, tag);
    }

    fn finish_session(&mut self) -> bool {
        self.progress_due = None;
        let reported = std::mem::take(&mut self.reported_start);
        if reported {
            self.report("Playing/Stopped", None, Some(Tag::PlaybackStopped));
            self.remember_position();
        }
        let plan = std::mem::take(&mut self.plan);
        self.stop_encoding(&plan);
        reported
    }

    /// Shows the new resume point right away, by the rules Jellyfin applies to the report.
    fn remember_position(&mut self) {
        let (position, runtime) = (self.player.position(), self.current.runtime);
        if runtime <= 0.0 {
            return;
        }
        let watched = position / runtime >= 0.9;
        let ticks = if watched || position / runtime < 0.05 { 0.0 } else { position * TICKS };
        let id = self.current.id.clone();
        self.update_items(&id, |item| {
            item.played |= watched;
            item.set_position(ticks);
        });
        if watched || ticks == 0.0 {
            self.prune_continue_watching(&id, watched);
        }
    }

    fn stop_encoding(&mut self, plan: &Plan) {
        if plan.method == Some(Method::Transcode) && !plan.session_id.is_empty() {
            let device_id = self.api.device_id().to_string();
            self.api.delete(
                "Videos/ActiveEncodings",
                &[("DeviceId", &device_id), ("PlaySessionId", &plan.session_id)],
                None,
            );
        }
    }

    // Segments and chapters

    fn fetch_markers(&mut self) {
        self.marker_generation += 1;
        let generation = self.marker_generation;
        self.refresh_segments();
        let id = encode(&self.current.id);
        self.api.get(&format!("MediaSegments/{id}"), &[], Tag::Segments { generation });
        // Shelf items omit chapters; fetch them without delaying playback.
        self.api.get(&format!("Items/{id}"), &[("UserId", &self.user_id)], Tag::Chapters { generation });
    }

    fn refresh_segments(&mut self) {
        self.segments = if self.server_segments.is_empty() {
            playback::chapter_segments(&self.current.chapters, self.current.runtime)
        } else {
            self.server_segments.clone()
        };
        self.emit(Signal::Changed);
    }

    // Next episode

    fn reset_next_episode(&mut self) {
        self.clear_prebuffer();
        self.next_generation += 1;
        self.next_episode = None;
        self.next_cancelled = false;
        self.emit(Signal::NextEpisode);
    }

    fn fetch_next_episode(&mut self) {
        if self.current.is_episode() && !self.current.series_id.is_empty() {
            let current = self.current.clone();
            self.fetch_following(&current, Tag::NextEpisode { generation: self.next_generation });
        }
    }

    fn next_episode_loaded(&mut self, result: &Value) {
        // StartItemId includes the current episode. Require it before accepting a successor.
        let episodes = self.items(result);
        let [current, next, ..] = episodes.as_slice() else { return };
        let follows = next.is_episode() && !next.id.is_empty() && next.id != self.current.id;
        if current.id == self.current.id && follows && next.series_id == self.current.series_id {
            self.next_episode = Some(next.clone());
            self.emit(Signal::NextEpisode);
            self.prebuffer_next();
        }
    }

    /// Opens the next episode in the background once the current one is fully downloaded.
    fn prebuffer_next(&mut self) {
        let Some(next) = self.next_episode.as_ref().filter(|_| !self.next_cancelled) else { return };
        if self.negotiating || self.prebuffer_attempted || !self.plan.valid() || !self.player.fully_buffered() {
            return;
        }
        let item_id = next.id.clone();
        self.prebuffer_attempted = true;
        self.prebuffer_generation += 1;
        // Only quality carries across episodes; sources and track indices are file-specific.
        let (mode, bitrate) = self.quality();
        let request = playback::request(&self.user_id, &mode, bitrate, 0);
        let path = format!("Items/{}/PlaybackInfo", encode(&item_id));
        let tag = Tag::Prebuffer { generation: self.prebuffer_generation, item_id, mode };
        self.api.post(&path, &request, Some(tag));
    }

    fn prebuffer_negotiated(&mut self, wanted: bool, item_id: &str, mode: &str, response: &Value, error: &str) {
        let plan = self.negotiate(response, item_id, mode, 0, "");
        match &plan.url {
            Some(url) if wanted && error.is_empty() && self.player.fully_buffered() => {
                self.player.prefetch(url.clone());
                self.next_plan = plan;
            }
            _ => self.stop_encoding(&plan),
        }
    }

    fn clear_prebuffer(&mut self) {
        self.prebuffer_generation += 1;
        self.prebuffer_attempted = false;
        self.player.clear_prefetch();
        let plan = std::mem::take(&mut self.next_plan);
        self.stop_encoding(&plan);
    }

    pub fn play_next(&mut self) {
        if !self.signed_in() || self.negotiating || self.next_cancelled {
            return;
        }
        let Some(next) = self.next_episode.clone() else { return };
        if !self.player.active() && self.plan.session_id.is_empty() {
            return;
        }
        // Remember current episode's tracks before moving on.
        self.remember_series_tracks();
        // Source IDs and stream indices belong to the previous file. Carry quality, and match remembered tracks.
        let mut options = PlayOptions { quality: self.options.quality, ..PlayOptions::default() };
        // Taking the plan keeps the reset below from stopping the encoding that becomes active.
        let plan = std::mem::take(&mut self.next_plan);
        self.finish_session();
        let Some(url) = plan.url.clone() else { return self.play(&next, false, options) };
        let source = Source::new(&plan.source);
        let matched = self.resolve_smart_tracks(&next, &source, &mut options);
        if matched && plan.method == Some(Method::Transcode) {
            self.stop_encoding(&plan);
            return self.play(&next, false, options);
        }
        self.smart_renegotiated = false;
        self.play_generation += 1;
        options.source_id = plan.media_source_id.clone();
        self.options = options;
        self.current = next;
        self.plan = plan;
        self.resume_paused = false;
        self.segments.clear();
        self.server_segments.clear();
        self.message.clear();
        // Advance the existing playlist entry to retain its demuxer cache.
        self.player.load(url, 0.0, self.plan.offset, self.current.runtime, self.settings.hardware_decoding());
        self.reset_next_episode();
        self.fetch_markers();
        self.fetch_next_episode();
        self.emit(Signal::Changed);
    }

    pub fn cancel_next(&mut self) {
        self.next_cancelled = true;
        self.clear_prebuffer();
        self.emit(Signal::NextEpisode);
    }

    /// The preview thumbnail for a position, when the server generated any.
    pub fn trickplay_frame(&self, seconds: f64) -> Option<TrickplayFrame> {
        let sizes = self.current.trickplay[&self.plan.media_source_id].as_object()?;
        let get = |info: &Value, key: &str| integer(info, key).filter(|&n| n > 0);
        // Use the smallest available thumbnail to keep scrubbing responsive.
        let info = sizes.values().filter(|info| get(info, "Width").is_some()).min_by_key(|info| get(info, "Width"))?;
        let (columns, rows) = (get(info, "TileWidth")?, get(info, "TileHeight")?);
        let (width, height) = (get(info, "Width")?, get(info, "Height")?);
        let (interval, count) = (get(info, "Interval")?, get(info, "ThumbnailCount")?);
        let frame = ((seconds.max(0.0) * 1000.0 / interval as f64) as i64).min(count - 1);
        let per_sheet = columns.checked_mul(rows)?;
        let (sheet, tile) = (frame / per_sheet, frame % per_sheet);
        let path = format!("Videos/{}/Trickplay/{width}/{sheet}.jpg", encode(&self.current.id));
        let mut url = playback::endpoint(self.api.server()?, &path);
        url.query_pairs_mut()
            .append_pair("ApiKey", self.api.token())
            .append_pair("MediaSourceId", &self.plan.media_source_id);
        Some(TrickplayFrame {
            url: url.into(),
            width,
            height,
            columns,
            rows,
            column: tile % columns,
            row: tile / columns,
        })
    }

    #[cfg(test)]
    pub fn theme_player(&self) -> &Player {
        &self.theme_player
    }
}

/// Episodes and seasons share their series' theme.
fn theme_context(item: &Item) -> &str {
    if item.series_id.is_empty() { &item.id } else { &item.series_id }
}
