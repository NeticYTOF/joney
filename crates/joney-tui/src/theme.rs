//! Theme: a look, and its colours by name. This is janem's, without the file.
//!
//! No look fills the window. The paper is a colour the terminal's own background is asked to
//! be (see `backdrop`), so whatever the terminal lets through still comes through it.
//!
//! Nothing in the interface picks a raw colour. A widget asks the theme for a token by name.

use ratatui::style::{Color, Modifier, Style};

use crate::looks::{GLAZES, INKS, Look, hex};

/// every colour the interface uses, by name
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    /// the paper: what the terminal's own background is asked to be, and what is written on
    /// the one row that is filled
    Bg,
    /// the lists either side of the conversation. the paper in every look
    Surface,
    /// everything else that is not a panel. the paper in every look
    Canvas,
    /// the open row while the keys are elsewhere. the paper in every look
    SurfaceAlt,
    /// popups and menus. the paper in every look
    Overlay,
    /// thin rules and the empty part of a bar
    Border,
    /// scroll thumbs and reaction chips
    BorderFocus,
    /// message bodies, list items
    Text,
    /// titles, and what is being typed
    TextStrong,
    /// timestamps, secondary text
    Muted,
    /// disabled and placeholder
    Faint,
    /// you: the row your keys are on, and mentions of you
    Accent,
    /// accent on dim surfaces
    AccentDim,
    /// online, connected
    Ok,
    /// idle, degraded
    Warn,
    /// errors, do not disturb
    Danger,
    /// links, bot tags
    Info,
    /// inline code and code blocks
    Code,
    /// behind a message that mentions you. the paper in every look
    MentionBg,
    /// unread markers
    Unread,
}

impl Token {
    /// every token, so the loader can walk them
    pub const ALL: [Self; 20] = [
        Self::Bg,
        Self::Surface,
        Self::Canvas,
        Self::SurfaceAlt,
        Self::Overlay,
        Self::Border,
        Self::BorderFocus,
        Self::Text,
        Self::TextStrong,
        Self::Muted,
        Self::Faint,
        Self::Accent,
        Self::AccentDim,
        Self::Ok,
        Self::Warn,
        Self::Danger,
        Self::Info,
        Self::Code,
        Self::MentionBg,
        Self::Unread,
    ];
}

/// a resolved theme: the look it started from, a colour per token and the icon set
#[derive(Debug, Clone)]
pub struct Theme {
    look: Look,
    colors: [Color; Token::ALL.len()],
    /// paint the paper into every cell rather than asking the terminal for it. it cannot be
    /// seen through, so it is only for a terminal that will not change its own background
    pub fill: bool,
    /// draw the scenery in dots, for a terminal that has no character for a small block
    pub coarse: bool,
    /// which glyph set to draw with
    pub icons: crate::icons::Icons,
}

impl Default for Theme {
    fn default() -> Self {
        Self::of(Look::default())
    }
}

impl Theme {
    /// a number that is another one when anything drawn with this theme would look different
    pub fn stamp(&self, state: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        (self.look as usize, self.colors, self.fill, self.coarse, self.icons).hash(state);
    }

    /// a look as it ships
    pub fn of(look: Look) -> Self {
        let mut theme = Self {
            look,
            colors: [Color::Reset; Token::ALL.len()],
            fill: false,
            coarse: false,
            icons: crate::icons::Icons::nerd(),
        };
        theme.wear(look);
        theme
    }

    /// change the look, keeping the icons
    pub fn wear(&mut self, look: Look) {
        self.look = look;
        for token in Token::ALL {
            self.colors[token as usize] = look.color(token);
        }
    }

    /// which look this is
    pub const fn look(&self) -> Look {
        self.look
    }

    /// what the words are read against: what the terminal's background was asked to be
    pub const fn paper(&self) -> Color {
        self.color(Token::Bg)
    }

    /// what is behind the words on a plane. the paper stands in for a plane that is not
    /// filled, because the terminal's own background has no numbers to work with
    pub fn ground(&self, plane: Token) -> Color {
        match self.color(plane) {
            Color::Reset => self.paper(),
            color => color,
        }
    }

    /// a pigment any distance round the ring of them, blended into the next one along
    pub fn pigment(&self, at: f32) -> Color {
        let ring = &self.look.recipe().pigments;
        let at = at.rem_euclid(1.0) * ring.len() as f32;
        let one = at as usize % ring.len();
        crate::paint::mix(hex(ring[one]), hex(ring[(one + 1) % ring.len()]), at.fract())
    }

    /// the paper with some of a colour in it, as much as `most` and no more than leaves
    /// `words` readable on it
    pub fn wash(&self, color: Color, words: Color, most: f32) -> Color {
        let mut share = most;
        loop {
            let ground = crate::paint::mix(self.paper(), color, share);
            if share < 0.05 || crate::paint::contrast(words, ground) >= 4.5 {
                return ground;
            }
            share -= 0.03;
        }
    }

    /// what is behind the row the keys are on
    pub fn lit(&self) -> Color {
        self.wash(self.color(Token::Accent), self.color(Token::TextStrong), 0.3)
    }

    /// what is behind the message the cursor is on, which has a lot of words to read
    pub fn near(&self) -> Color {
        self.wash(self.color(Token::Accent), self.color(Token::Faint), 0.1)
    }

    /// the colour somebody gets when their server has not given them one
    pub fn hue(&self, at: u64) -> Color {
        let hues = if self.look.recipe().light { &INKS } else { &GLAZES };
        hex(hues[(at % hues.len() as u64) as usize])
    }

    /// the colour for a token
    pub const fn color(&self, token: Token) -> Color {
        self.colors[token as usize]
    }

    /// a plain style on a token
    pub fn style(&self, token: Token) -> Style {
        Style::default().fg(self.color(token))
    }

    /// text on a background token
    pub fn on(&self, foreground: Token, background: Token) -> Style {
        Style::default()
            .fg(self.color(foreground))
            .bg(self.color(background))
    }

    /// bold text in a token's colour
    pub fn bold(&self, token: Token) -> Style {
        Style::default()
            .fg(self.color(token))
            .add_modifier(Modifier::BOLD)
    }
}

/// one look turning into another: every colour on its way from what it was
///
/// only the event loop has one. it lends the theme the colours of this frame and takes them
/// back, so nothing else ever sees a theme that is half way somewhere
#[derive(Debug, Default)]
pub struct Dissolve {
    look: Option<Look>,
    from: Vec<Color>,
    shown: Vec<Color>,
    since: Option<std::time::Instant>,
}

impl Dissolve {
    const MS: f32 = 320.0;

    /// draw something in the colours of this moment
    pub fn during<T>(&mut self, app: &mut crate::app::App, draw: impl FnOnce(&crate::app::App) -> T) -> T {
        let goal = app.theme.colors;
        if self.look.is_some_and(|look| look != app.theme.look) && app.motion.on() && !app.theme.coarse {
            self.from.clone_from(&self.shown);
            self.since = Some(std::time::Instant::now());
        }
        self.look = Some(app.theme.look);
        if let Some(since) = self.since {
            let t = since.elapsed().as_secs_f32() * 1000.0 / Self::MS;
            if t >= 1.0 || !app.motion.on() {
                self.since = None;
            } else {
                let share = t * t * (3.0 - 2.0 * t);
                for (color, from) in app.theme.colors.iter_mut().zip(&self.from) {
                    *color = crate::paint::mix(*from, *color, share);
                }
            }
        }
        self.shown = app.theme.colors.to_vec();
        let out = draw(app);
        app.theme.colors = goal;
        out
    }

    /// whether it is still on its way
    pub const fn moving(&self) -> bool {
        self.since.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::contrast;

    #[test]
    fn one_look_turns_into_another_and_the_theme_is_never_left_half_way() {
        let mut app = crate::app::App::default();
        app.theme = Theme::of(Look::Creme);
        app.motion.set(true);
        let mut dissolve = Dissolve::default();
        let paper = |app: &crate::app::App| app.theme.paper();
        let creme = dissolve.during(&mut app, paper);
        app.theme.wear(Look::Tide);
        let first = dissolve.during(&mut app, paper);
        assert!(dissolve.moving());
        assert!(crate::paint::contrast(first, creme) < 1.5, "it starts from the old paper: {first:?}");
        assert_eq!(app.theme.paper(), Look::Tide.color(Token::Bg));
        std::thread::sleep(std::time::Duration::from_millis(350));
        assert_eq!(dissolve.during(&mut app, paper), Look::Tide.color(Token::Bg));
        assert!(!dissolve.moving());
        // and somebody who asked for stillness is given the new one at once
        app.motion.set(false);
        app.theme.wear(Look::Koi);
        assert_eq!(dissolve.during(&mut app, paper), Look::Koi.color(Token::Bg));
    }

    #[test]
    fn every_word_can_be_read_on_the_paper_of_every_look() {
        let mut wrong = Vec::new();
        for look in Look::ALL {
            let theme = Theme::of(look);
            let mut least = |what: String, color: Color, least: f32| {
                let ratio = contrast(color, theme.paper());
                if ratio < least {
                    wrong.push(format!("{} {what} is {ratio:.2}, wants {least}", look.name()));
                }
            };
            for token in Token::ALL {
                let wanted = match token {
                    Token::Text | Token::TextStrong | Token::Unread => 9.0,
                    Token::Border => 1.3,
                    Token::BorderFocus | Token::AccentDim => 2.0,
                    Token::Bg | Token::Surface | Token::Canvas => continue,
                    Token::SurfaceAlt | Token::Overlay | Token::MentionBg => continue,
                    _ => 4.5,
                };
                least(format!("{token:?}"), theme.color(token), wanted);
            }
            for at in 0..8 {
                least(format!("hue {at}"), theme.hue(at), 4.5);
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn no_look_fills_the_window_so_all_of_them_can_be_seen_through() {
        for look in Look::ALL {
            let theme = Theme::of(look);
            for plane in [Token::Surface, Token::Canvas, Token::SurfaceAlt, Token::Overlay, Token::MentionBg] {
                assert_eq!(theme.color(plane), Color::Reset, "{} {}", look.name(), format!("{plane:?}"));
            }
            assert!(!theme.fill);
        }
    }

    #[test]
    fn every_look_is_a_place_of_its_own() {
        for look in Look::ALL {
            assert_eq!(Look::named(look.name()), Some(look));
            for other in Look::ALL.into_iter().filter(|other| *other != look) {
                assert_ne!(other.recipe().scene, look.recipe().scene);
                assert_ne!(other.recipe().paper, look.recipe().paper);
                assert_ne!(other.recipe().mark, look.recipe().mark);
            }
        }
        assert_eq!(Look::named(" Marble "), Some(Look::Marble));
        assert_eq!(Look::named("nowhere"), None);
    }
}
