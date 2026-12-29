//! Playback controls: visibility, seeking, and the skip and next-episode prompts.

use crate::playback::{self, Segment, SegmentKind, TICKS};
use crate::shell::{Dialog, Focus, Key, Popup, Screen, Shell};
use crate::ui::Zone;

const HIDE_AFTER: f64 = 4.0;
const PAUSE_SCREEN_AFTER: f64 = 10.0;
/// Key presses closer together than this count as holding the key.
const HOLD: f64 = 0.4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Prompt {
    /// A button over the video.
    Skip(SegmentKind),
    /// The credits screen: the next episode, with the video in a corner.
    Next,
}

/// The answers on the credits screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NextAnswer {
    Play,
    Credits,
    Stop,
}

pub const NEXT_ANSWERS: [NextAnswer; 3] = [NextAnswer::Play, NextAnswer::Credits, NextAnswer::Stop];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Pause,
    Stop,
    Audio,
    Subtitles,
    Quality,
    Next,
}

#[derive(Clone, Debug, Default)]
pub struct PlayerUi {
    pub controls: bool,
    /// Title and summary shown after being paused for a while.
    pub pause_screen: bool,
    /// Live playback telemetry ("Stats for nerds").
    pub stats: bool,
    /// Position being previewed, before it is confirmed.
    pub preview: Option<f64>,
    /// Horizontal stick position, -1 to 1, with the dead zone removed.
    axis: f64,
    held: f64,
    direction: i32,
    last_key: f64,
    repeats: u32,
    last_tick: f64,
    hide_at: f64,
    pause_at: f64,
    pub(crate) paused: bool,
    item: String,
    dismissed: Option<Segment>,
    next_dismissed: bool,
}

impl PlayerUi {
    pub fn open(&mut self, now: f64) {
        *self = PlayerUi {
            controls: true,
            hide_at: now + HIDE_AFTER,
            axis: self.axis,
            last_tick: now,
            ..PlayerUi::default()
        };
    }

    /// Seconds of video per second for the current stick position.
    pub fn speed(&self) -> f64 {
        if self.axis == 0.0 {
            return 0.0;
        }
        (4.0 + 116.0 * ((self.axis.abs() - 0.2) / 0.8).powi(2)) * (1.0 + (self.held / 2.0).min(3.0))
    }
}

impl Shell {
    pub fn seekable(&self) -> bool {
        self.app.player.active() && self.app.player.duration() > 0.0 && !self.app.playback_pending()
    }

    /// The previewed position, or the current one.
    pub fn shown_position(&self) -> f64 {
        self.player.preview.unwrap_or_else(|| self.app.player.position())
    }

    fn segment(&self) -> Option<Segment> {
        playback::active_segment(self.app.segments(), self.app.player.position())
    }

    /// Whether nothing on screen is moving.
    pub fn at_rest(&self) -> bool {
        self.app.player.paused() && self.player.preview.is_none()
    }

    /// The segment that runs to the end of the file, if any.
    fn final_segment(&self) -> Option<Segment> {
        // Segment providers and the decoded duration can differ by a fraction of a second.
        let duration = self.app.player.duration();
        self.app.segments().last().copied().filter(|last| duration > 0.0 && (last.end - duration).abs() <= 1.0)
    }

    /// When the next episode is first offered.
    fn credits_from(&self) -> f64 {
        self.final_segment().map_or((self.app.player.duration() - 30.0).max(0.0), |segment| segment.start)
    }

    /// How much of the time before the next episode starts has passed, from 0 to 1.
    pub fn credits_progress(&self) -> f64 {
        let from = self.credits_from();
        ((self.app.player.position() - from) / (self.app.player.duration() - from).max(1.0)).clamp(0.0, 1.0)
    }

    /// The prompt that applies now, dismissed or not.
    fn available_prompt(&self) -> Option<Prompt> {
        if !self.seekable() {
            return None;
        }
        let last = self.final_segment();
        if self.app.autoplay_next() && self.app.player.position() >= self.credits_from() {
            return Some(Prompt::Next);
        }
        // Skipping the final credits would only end the episode; the next-episode prompt covers them.
        let segment = self.segment()?;
        let covered = self.app.next_episode().is_some() && last == Some(segment);
        (!covered).then_some(Prompt::Skip(segment.kind))
    }

    /// The prompt on screen.
    pub fn prompt(&self) -> Option<Prompt> {
        if self.player.preview.is_some() || self.player.pause_screen {
            return None;
        }
        self.available_prompt().filter(|prompt| match prompt {
            // The controls need the whole window. The screen returns when they hide.
            Prompt::Next => !self.player.next_dismissed && !self.player.controls,
            Prompt::Skip(_) => self.player.dismissed != self.segment(),
        })
    }

    /// Whether the next episode fills the window and the video plays in a corner.
    pub fn credits_screen(&self) -> bool {
        self.screen() == Screen::Player && self.prompt() == Some(Prompt::Next)
    }

    pub fn controls(&self) -> Vec<Control> {
        let mut controls = vec![Control::Pause, Control::Stop, Control::Audio, Control::Subtitles, Control::Quality];
        if self.app.autoplay_next() {
            controls.push(Control::Next);
        }
        controls
    }

    /// The chapter and segment names at a position.
    pub fn seek_context(&self, position: f64) -> String {
        let tr = self.tr();
        let chapters = playback::ordered_chapters(&self.app.current_item().chapters, self.app.player.duration());
        let chapter = chapters.iter().rposition(|chapter| chapter.ticks / TICKS <= position).map(|index| {
            let name = &chapters[index].name;
            if name.is_empty() { format!("{} {}", tr.chapter_word, index + 1) } else { name.clone() }
        });
        let segment =
            playback::active_segment(self.app.segments(), position).map(|segment| tr.segment_label(segment.kind));
        // Chapters are often named after the segment they cover.
        let segment = segment.filter(|label| !chapter.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(label)));
        chapter.into_iter().chain(segment.map(String::from)).collect::<Vec<_>>().join(" · ")
    }

    /// Shows the controls and restarts the timers that hide them.
    pub fn player_activity(&mut self) {
        self.player.pause_screen = false;
        self.player.controls = true;
        self.player.hide_at = self.now + HIDE_AFTER;
        self.player.pause_at = self.now + PAUSE_SCREEN_AFTER;
    }

    /// Moving the pointer brings up the controls, except where there are buttons already.
    pub fn pointer_moved(&mut self) {
        if !self.credits_screen() {
            self.player_activity();
        }
    }

    pub fn hide_overlay(&mut self) {
        self.player.controls = false;
        self.player.pause_screen = false;
        self.player.preview = None;
        self.player.pause_at = self.now + PAUSE_SCREEN_AFTER;
        self.focus = Focus::NONE;
    }

    pub(crate) fn tick_player(&mut self) {
        let now = self.now;
        let elapsed = (now - self.player.last_tick).clamp(0.0, 0.1);
        self.player.last_tick = now;

        let id = &self.app.current_item().id;
        if *id != self.player.item {
            self.player.item = id.clone();
            self.player.dismissed = None;
            self.player.next_dismissed = false;
            // The question was about the episode that just ended.
            self.popups.retain(|popup| !matches!(popup.dialog, Dialog::Stop { .. }));
        }

        let paused = self.app.player.active() && self.app.player.paused();
        if let Some(Popup { dialog: Dialog::Stop { resume, .. }, .. }) = self.popups.last_mut() {
            // A stream that finishes loading behind the question must wait for the answer.
            if self.app.player.active() && !paused {
                *resume = true;
                self.app.player.set_paused(true);
            }
            self.player.paused = true;
            return;
        }
        let credits = self.credits_screen();
        if paused != self.player.paused {
            self.player.paused = paused;
            if !credits {
                self.player_activity();
            }
        }

        self.scrub(elapsed);
        let idle = self.popups.is_empty() && self.player.preview.is_none();
        if idle && !paused && self.player.controls && now >= self.player.hide_at {
            let focus = self.focus;
            self.hide_overlay();
            // The prompt stays, with the same answer selected.
            if focus.zone == Zone::Prompt {
                self.focus = focus;
            }
        }
        if idle && paused && !credits && !self.player.pause_screen && now >= self.player.pause_at {
            self.hide_overlay();
            self.player.pause_screen = true;
        }
        if self.focus.zone == Zone::Prompt && self.prompt().is_none() {
            self.focus = Focus::NONE;
        }
        // With nothing else on screen, the prompt is what a press should answer.
        if self.focus.zone == Zone::None && !self.player.controls && idle && self.prompt().is_some() {
            self.focus = Focus::new(Zone::Prompt, 0, 0);
        }
    }

    pub(crate) fn player_key(&mut self, key: Key, repeat: bool) {
        if self.app.playback_pending() && key != Key::Back {
            return;
        }
        match key {
            Key::Extra => {
                self.pointer_moved();
                return self.app.player.toggle_pause();
            }
            Key::Info => return self.open_dialog(Dialog::Info),
            Key::Stats => {
                self.player.stats = !self.player.stats;
                return;
            }
            _ => {}
        }
        let credits = self.credits_screen();
        if credits && self.focus.zone != Zone::Prompt {
            self.focus = Focus::new(Zone::Prompt, 0, 0);
        }
        match (self.focus.zone, key) {
            (Zone::Seek, Key::Back) if self.player.preview.is_some() => {
                self.cancel_seek();
                self.player_activity();
            }
            (_, Key::Back) => self.player_back(),

            (Zone::Seek, Key::Accept) => match self.player.preview.take() {
                Some(target) => {
                    self.cancel_seek();
                    self.player_activity();
                    self.app.seek_relative(target - self.app.player.position());
                }
                None => {
                    self.player_activity();
                    self.app.player.toggle_pause();
                }
            },
            (Zone::Seek, Key::Up) => {
                self.cancel_seek();
                self.focus_prompt();
            }
            (Zone::Seek, Key::Down) => {
                self.cancel_seek();
                self.player_activity();
                self.focus = Focus::new(Zone::Controls, 0, 0);
            }

            (Zone::Controls, Key::Up) => {
                self.player_activity();
                self.focus = if self.seekable() { Focus::new(Zone::Seek, 0, 0) } else { Focus::NONE };
            }
            (Zone::Controls, Key::Left | Key::Right) => {
                self.player_activity();
                let last = self.controls().len() - 1;
                let index = self.focus.index;
                self.focus.index = if key == Key::Left { index.saturating_sub(1) } else { (index + 1).min(last) };
            }
            (Zone::Controls, Key::Accept) => self.control(self.focus.index),
            (Zone::Controls, Key::Down) => self.player_activity(),

            (Zone::Prompt, Key::Accept) => self.answer_prompt(self.focus.index),
            (Zone::Prompt, Key::Up) if credits => {}
            (Zone::Prompt, Key::Up) => self.hide_overlay(),
            (Zone::Prompt, Key::Left | Key::Right) if credits => {
                let index = self.focus.index;
                self.focus.index =
                    if key == Key::Left { index.saturating_sub(1) } else { (index + 1).min(NEXT_ANSWERS.len() - 1) };
            }
            (Zone::Prompt, Key::Down) => {
                self.player_activity();
                self.focus = Focus::new(Zone::Seek, 0, 0);
            }

            // Nothing is focused, or only the skip button: arrows act on the video.
            (_, Key::Up) => self.hide_overlay(),
            (_, Key::Accept) => {
                self.player_activity();
                self.app.player.toggle_pause();
            }
            (_, Key::Left | Key::Right) => {
                self.player_activity();
                if self.seekable() {
                    self.focus = Focus::new(Zone::Seek, 0, 0);
                    self.nudge_key(if key == Key::Left { -1 } else { 1 }, repeat);
                }
            }
            (_, Key::Down) => {
                self.player_activity();
                self.focus = if self.prompt().is_some() {
                    Focus::new(Zone::Prompt, 0, 0)
                } else if self.seekable() {
                    Focus::new(Zone::Seek, 0, 0)
                } else {
                    Focus::new(Zone::Controls, 0, 0)
                };
            }
            _ => {}
        }
    }

    /// Hides whatever is on screen first; with nothing left to hide, offers to stop.
    fn player_back(&mut self) {
        let prompt = self.prompt();
        if self.player.controls || self.player.pause_screen || prompt.is_some() {
            match self.available_prompt() {
                // Hiding the controls comes first, and brings the credits screen up.
                Some(Prompt::Next) => self.player.next_dismissed |= prompt.is_some(),
                Some(Prompt::Skip(_)) => self.player.dismissed = self.segment(),
                None => {}
            }
            return self.hide_overlay();
        }
        self.ask_to_stop();
    }

    fn ask_to_stop(&mut self) {
        let resume = self.app.player.active() && !self.app.player.paused();
        if resume {
            self.app.player.set_paused(true);
        }
        let mark_watched =
            matches!(self.segment().map(|segment| segment.kind), Some(SegmentKind::Outro | SegmentKind::Preview));
        self.open_dialog(Dialog::Stop { resume, mark_watched });
    }

    /// Moves to the prompt, bringing it back if it was dismissed.
    fn focus_prompt(&mut self) {
        self.player_activity();
        self.player.next_dismissed = false;
        self.player.dismissed = None;
        if self.available_prompt() == Some(Prompt::Next) {
            self.hide_overlay();
        }
        if self.prompt().is_some() {
            self.focus = Focus::new(Zone::Prompt, 0, 0);
        } else {
            self.hide_overlay();
        }
    }

    fn answer_prompt(&mut self, index: usize) {
        match (self.prompt(), index) {
            (Some(Prompt::Skip(_)), _) => self.app.skip_segment(),
            (Some(Prompt::Next), index) => match NEXT_ANSWERS.get(index) {
                Some(NextAnswer::Play) => self.app.play_next(),
                Some(NextAnswer::Credits) => self.app.cancel_next(),
                Some(NextAnswer::Stop) => self.app.stop_playback(),
                None => {}
            },
            (None, _) => {}
        }
        self.focus = Focus::NONE;
    }

    fn control(&mut self, index: usize) {
        self.player_activity();
        match self.controls().get(index) {
            Some(Control::Pause) => self.app.player.toggle_pause(),
            Some(Control::Stop) => self.ask_to_stop(),
            Some(Control::Audio) => self.open_dialog(Dialog::Audio),
            Some(Control::Subtitles) => self.open_dialog(Dialog::Subtitles),
            Some(Control::Quality) => self.open_dialog(Dialog::Quality),
            Some(Control::Next) => self.app.play_next(),
            None => {}
        }
    }

    // Seeking

    fn cancel_seek(&mut self) {
        self.player.preview = None;
        self.player.held = 0.0;
        self.player.direction = 0;
    }

    fn nudge(&mut self, seconds: f64) {
        if self.seekable() {
            let end = (self.app.player.duration() - 1.0).max(0.0);
            self.player.preview = Some((self.shown_position() + seconds).clamp(0.0, end));
            self.player_activity();
        }
    }

    /// One step of 5 seconds, growing to a minute while the key is held.
    fn nudge_key(&mut self, sign: i32, repeat: bool) {
        let ui = &mut self.player;
        let held = ui.direction == sign && (repeat || self.now - ui.last_key < HOLD);
        ui.repeats = if held { ui.repeats + 1 } else { 0 };
        ui.last_key = self.now;
        ui.direction = sign;
        let step = (5.0 * f64::from(1 + ui.repeats / 6)).min(60.0);
        self.nudge(f64::from(sign) * step);
    }

    /// The stick moved horizontally. Scrubs when the seek bar or the bare video is focused.
    pub fn stick(&mut self, axis: f64) {
        self.player.axis = axis;
        let video = matches!(self.focus.zone, Zone::None | Zone::Prompt) && self.prompt() != Some(Prompt::Next);
        if axis != 0.0 && self.playing() && self.popups.is_empty() && self.seekable() && video {
            self.player_activity();
            self.focus = Focus::new(Zone::Seek, 0, 0);
            self.nudge(0.0);
        }
    }

    fn scrub(&mut self, elapsed: f64) {
        if self.player.axis == 0.0 || !self.scrubbing() || !self.seekable() {
            self.player.held = 0.0;
            return;
        }
        let sign = if self.player.axis < 0.0 { -1 } else { 1 };
        if self.player.direction != sign {
            self.player.held = 0.0;
        }
        self.player.direction = sign;
        self.player.held += elapsed;
        self.nudge(f64::from(sign) * self.player.speed() * elapsed);
    }

    /// A drag that was interrupted, as when another window takes over.
    pub fn cancel_drag(&mut self) {
        if self.screen() == Screen::Player && self.player.preview.is_some() {
            self.cancel_seek();
            self.player_activity();
        }
    }

    /// A pointer drag on the seek bar. `done` confirms the position.
    pub fn drag_seek(&mut self, fraction: f64, done: bool) {
        if !self.seekable() || !self.popups.is_empty() {
            return;
        }
        self.focus = Focus::new(Zone::Seek, 0, 0);
        let duration = self.app.player.duration();
        self.player.preview = Some((fraction * duration).clamp(0.0, (duration - 1.0).max(0.0)));
        self.player_activity();
        if done {
            self.player_key(Key::Accept, false);
        }
    }
}
