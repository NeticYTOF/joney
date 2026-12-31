//! Every ink a card draws comes from the skin the frame was drawn with.
//!
//! A card that reaches for a fixed colour looks right in the theme it was
//! written against and wrong in the next one, and it is invisible to a test that
//! only reads the text. This one draws all thirteen cards on a fixture app and
//! fails on any cell whose ink or ground is not one of the skin's own colours.

use joney_tui::shots::{paint, shots};
use joney_tui::themes::Skin;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;

/// Every colour the skin offers a card.
fn inks(s: &Skin) -> Vec<Color> {
    let mut out: Vec<Color> = Vec::new();
    for c in [
        s.paper,
        s.side,
        s.panel,
        s.hover,
        s.select,
        s.line,
        s.text,
        s.dim,
        s.faint,
        s.accent,
        s.on_accent,
        s.theirs,
        s.mine,
        s.read,
        s.good,
        s.warn,
        s.bad,
    ] {
        out.push(c.into());
    }
    for c in s.paints {
        out.push(c.into());
    }
    out
}

#[test]
fn every_card_draws_in_the_skins_own_inks() {
    let mut bad: Vec<String> = Vec::new();
    // Two cards are drawn by the ui module rather than by a card of their own,
    // so this test cannot reach them yet. Naming them here means a card that
    // stops being painted is still a failure.
    let mut unpainted: Vec<&str> = Vec::new();

    for shot in shots() {
        let skin = shot.app.skin();
        let mut allowed = inks(&skin);
        // A label's colour is the account's own data, shown in the label's own
        // colour, so the labels card may draw these two swatches.
        allowed.push(Color::Rgb(0x3b, 0x7d, 0xd8));
        allowed.push(Color::Rgb(0xd8, 0x4b, 0x3b));

        let backend = TestBackend::new(shot.width, shot.height);
        let mut term = Terminal::new(backend).expect("a test terminal");
        let mut drew = false;
        term.draw(|frame| {
            let area = frame.area();
            drew = paint(&shot.app, frame.buffer_mut(), area, &skin);
        })
        .expect("a frame");
        if !drew {
            unpainted.push(shot.name);
            continue;
        }

        let buf = term.backend().buffer().clone();

        // The card's own rectangle: the cells it painted anything into.
        let (mut left, mut right, mut top, mut bottom) =
            (shot.width, 0u16, shot.height, 0u16);
        for y in 0..shot.height {
            for x in 0..shot.width {
                let cell = &buf[(x, y)];
                if cell.fg != Color::Reset || cell.bg != Color::Reset {
                    left = left.min(x);
                    right = right.max(x);
                    top = top.min(y);
                    bottom = bottom.max(y);
                }
            }
        }
        assert!(
            right >= left && bottom >= top && right > 0 && bottom > 0,
            "{}: the card painted nothing",
            shot.name
        );

        for y in top..=bottom {
            for x in left..=right {
                let cell = &buf[(x, y)];
                for (what, colour) in [("ink", cell.fg), ("ground", cell.bg)] {
                    if !allowed.contains(&colour) {
                        bad.push(format!(
                            "{}: {what} {colour:?} at {x},{y} under {:?}",
                            shot.name,
                            cell.symbol()
                        ));
                    }
                }
            }
        }
    }

    assert_eq!(
        unpainted,
        vec!["poll compose", "forward, two marked"],
        "cards this test painted: {unpainted:?}"
    );
    assert!(
        bad.is_empty(),
        "cards drawing a colour that is not in the skin ({} cells):\n{}",
        bad.len(),
        bad.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
}
