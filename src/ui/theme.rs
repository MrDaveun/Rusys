use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType},
};

pub const TRACK: Color = Color::DarkGray;

pub fn border_type(rounded: bool) -> BorderType {
    if rounded {
        BorderType::Rounded
    } else {
        BorderType::Plain
    }
}

pub fn active_border_type(rounded: bool) -> BorderType {
    if rounded {
        BorderType::Rounded
    } else {
        BorderType::Thick
    }
}

pub fn base_block(rounded: bool) -> Block<'static> {
    Block::bordered().border_type(border_type(rounded))
}

pub fn panel_block(
    title: impl Into<String>,
    is_active: bool,
    accent: Color,
    rounded: bool,
) -> Block<'static> {
    let title = title.into();
    if is_active {
        Block::bordered()
            .border_type(active_border_type(rounded))
            .border_style(Style::default().fg(accent).add_modifier(Modifier::BOLD))
            .title(Line::from(Span::styled(
                format!(" ▶{}", title),
                Style::default()
                    .fg(accent)
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD),
            )))
    } else {
        Block::bordered()
            .border_type(border_type(rounded))
            .border_style(muted())
            .title(Line::from(title))
    }
}

pub fn panel_block_with_edit(
    title: impl Into<String>,
    is_active: bool,
    is_edit_selected: bool,
    accent: Color,
    rounded: bool,
) -> Block<'static> {
    if is_edit_selected {
        let raw = title.into();
        let trimmed = raw.trim();
        return Block::bordered()
            .border_type(BorderType::Double)
            .border_style(Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
            .title(Line::from(Span::styled(
                format!(" EDIT: {} ", trimmed),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::REVERSED | Modifier::BOLD),
            )));
    }
    panel_block(title, is_active, accent, rounded)
}

pub fn selection_style(is_active: bool) -> Style {
    if is_active {
        Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::BOLD)
    }
}

pub fn selection_symbol(is_active: bool) -> &'static str {
    if is_active {
        "▶ "
    } else {
        "• "
    }
}

pub fn muted() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}

#[cfg(test)]
mod tests {
    use ratatui::{
        backend::TestBackend,
        style::{Color, Modifier},
        Terminal,
    };

    use super::{
        muted, panel_block, panel_block_with_edit, selection_style, selection_symbol,
    };

    #[test]
    fn active_selection_is_reversed_and_inactive_is_not() {
        assert!(selection_style(true).add_modifier.contains(Modifier::REVERSED));
        assert!(!selection_style(false).add_modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn selection_symbols_differ_between_active_and_inactive() {
        assert_ne!(selection_symbol(true), selection_symbol(false));
        assert_eq!(selection_symbol(true).chars().count(), selection_symbol(false).chars().count());
    }

    #[test]
    fn muted_style_does_not_depend_on_a_specific_color() {
        assert_eq!(muted().fg, None);
        assert!(muted().add_modifier.contains(Modifier::DIM));
    }

    #[test]
    fn edit_selected_panel_renders_edit_prefix() {
        let mut terminal = Terminal::new(TestBackend::new(40, 5)).unwrap();
        terminal
            .draw(|frame| {
                let block = panel_block_with_edit(" Hardware ", false, true, Color::Magenta, true);
                frame.render_widget(block, frame.area());
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("EDIT: Hardware"));
    }

    #[test]
    fn rounded_and_square_borders_use_distinct_corners() {
        let corner_for = |rounded: bool, active: bool| -> String {
            let mut terminal = Terminal::new(TestBackend::new(20, 4)).unwrap();
            terminal
                .draw(|frame| {
                    let block = panel_block(" Test ", active, Color::Cyan, rounded);
                    frame.render_widget(block, frame.area());
                })
                .unwrap();
            terminal.backend().buffer().content()[0].symbol().to_string()
        };

        assert_eq!(corner_for(true, false), "╭");
        assert_eq!(corner_for(true, true), "╭");
        assert_eq!(corner_for(false, false), "┌");
        assert_eq!(corner_for(false, true), "┏");
    }
}
