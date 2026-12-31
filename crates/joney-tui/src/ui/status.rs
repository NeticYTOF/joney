//! The bottom line: whether joney is connected, which look is on, and the keys that mean
//! something right now. It is janem's.

use joney_protocol::BridgeConnState;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Span;

use super::{cell_width, hit, over};
use crate::app::{App, Focus, Hit};
use crate::paint;
use crate::popup::Act;
use crate::theme::Token;

pub(super) fn draw(buf: &mut Buffer, app: &App, area: Rect) {
    let theme = &app.theme;
    let (label, token) = match app.link {
        BridgeConnState::Ok => ("connected", Token::Ok),
        BridgeConnState::Offline => ("offline", Token::Danger),
        BridgeConnState::Reconnecting => ("connecting", Token::Warn),
        BridgeConnState::LoggedOut => ("not linked", Token::Danger),
    };
    let ready = app.link == BridgeConnState::Ok;
    let pulse = if ready { 1.0 } else { 0.35 + 0.65 * app.motion.breath(1400.0, 0.0) };
    let me = app.accounts.first().map(|account| account.display_name.trim()).filter(|name| ready && !name.is_empty());
    let mut spans = vec![
        Span::styled("\u{25cf} ", ratatui::style::Style::default().fg(paint::mix(theme.color(Token::Border), theme.color(token), pulse))),
        // while it is working the dot says so, and the words are who is signed in
        Span::styled(super::fit(me.unwrap_or(label), 20), theme.style(if ready { Token::Muted } else { token })),
    ];
    // the look by name, which is also the button that changes it
    if area.width >= 80 && app.popup.is_none() {
        let made = theme.look().recipe();
        let name = format!("{} {}", made.mark, made.name);
        let from = area.x + 1 + paint::width_of(&spans) as u16 + 2;
        let spot = Rect::new(from, area.y, cell_width(&name) as u16 + 4, 1);
        hit(app, spot, Hit::Do(Act::Themes));
        spans.push(Span::raw("  "));
        spans.push(Span::styled(name, if over(app, spot) { theme.bold(Token::Accent) } else { theme.style(Token::Accent) }));
        spans.push(Span::styled("  F2", theme.style(Token::Faint)));
    }
    let used = paint::width_of(&spans) + 2;
    paint::write(buf, area.x + 1, area.y, area.right(), &spans);
    // a connection that comes or goes is said in a new line, not in a word that was swapped
    let told = app.motion.enter(&format!("connection:{token:?}"), 320.0);
    paint::veil(buf, Rect { width: area.width.min(used as u16), ..area }, theme.paper(), (1.0 - told) * 0.8);

    // the keys sit at the far end, where they stay put while the left side changes. a hint
    // that does not fit gives way whole keys at a time, never half a word
    let mut parts: Vec<&str> = hint(app).split("  ").collect();
    while !parts.is_empty() {
        let said = parts.join("  ");
        let wide = cell_width(&said);
        if used + wide + 2 <= area.width as usize {
            paint::write(buf, area.right() - wide as u16 - 1, area.y, area.right(), &paint::keys(theme, &said));
            break;
        }
        // the key that lists every other key is the last one to go
        let last = parts.len() - 1;
        parts.remove(if last > 0 && parts[last] == "F1 help" { last - 1 } else { last });
    }
}

/// the keys worth naming, given where the keys are going
fn hint(app: &App) -> &'static str {
    if app.popup.is_some() {
        // the popup names its own keys, and two sets of keys on screen is one too many
        return "";
    }
    if app.linking.is_some() {
        return "Enter use my phone number  Esc not now";
    }
    match app.focus {
        Focus::List if !app.query.text.is_empty() => "Enter open  Esc stop searching  \u{2191}\u{2193} choose",
        Focus::List => "\u{2191}\u{2193} choose  Enter open  Tab write  F1 help",
        Focus::Talk => "Enter reply, react and more  \u{2191}\u{2193} choose  Esc back to writing  F1 help",
        Focus::Write if app.editing.is_some() => "Enter save  Esc leave it as it was",
        Focus::Write if app.replying.is_some() => "Enter send the reply  Esc don't reply",
        Focus::Write => "Enter send  \u{2191} pick a message  Esc chats  F1 help",
    }
}
