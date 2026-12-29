mod config;
mod hardware;
mod history;
mod network;
mod process;
mod system;
mod ui;

use std::time::{Duration, Instant};

use config::MoveDir;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ui::AppData;

fn main() -> std::io::Result<()> {
    let mut app = AppData::new();
    let refresh_interval = Duration::from_secs(1);
    let mut last_tick = Instant::now();

    ratatui::run(|terminal| {
        loop {
            terminal.draw(|frame| ui::draw(frame, &mut app))?;

            let timeout = refresh_interval.saturating_sub(last_tick.elapsed());
            if event::poll(timeout)? {
                if let Event::Key(key) = event::read()? {
                    if key.kind == KeyEventKind::Press {
                        if app.is_filtering_processes {
                            match key.code {
                                KeyCode::Enter => app.finish_process_filter(),
                                KeyCode::Esc => app.cancel_or_clear_process_filter(),
                                KeyCode::Backspace => app.pop_filter_char(),
                                KeyCode::Down => app.select_next(),
                                KeyCode::Up => app.select_prev(),
                                KeyCode::Char(c) => app.push_filter_char(c),
                                _ => {}
                            }
                        } else if app.is_editing_layout {
                            match key.code {
                                KeyCode::Char('e')
                                | KeyCode::Char('q')
                                | KeyCode::Esc
                                | KeyCode::Enter => app.exit_edit_mode(),
                                KeyCode::Tab => app.edit_select_next(),
                                KeyCode::BackTab => app.edit_select_prev(),
                                KeyCode::Char(c @ '1'..='6') => {
                                    app.edit_select_number((c as u8 - b'0') as usize);
                                }
                                KeyCode::Char(' ') | KeyCode::Char('v') => {
                                    app.edit_toggle_visibility();
                                }
                                KeyCode::Char('b') => {
                                    app.edit_toggle_borders();
                                }
                                KeyCode::Left | KeyCode::Char('h') => {
                                    app.edit_move(MoveDir::Left);
                                }
                                KeyCode::Right | KeyCode::Char('l') => {
                                    app.edit_move(MoveDir::Right);
                                }
                                KeyCode::Up | KeyCode::Char('k') => {
                                    app.edit_move(MoveDir::Up);
                                }
                                KeyCode::Down | KeyCode::Char('j') => {
                                    app.edit_move(MoveDir::Down);
                                }
                                KeyCode::Char('0') | KeyCode::Backspace => {
                                    app.edit_reset_layout();
                                }
                                _ => {}
                            }
                        } else {
                            match key.code {
                                KeyCode::Char('q') => break,
                                KeyCode::Esc => {
                                    if app.expanded_panel.is_some() {
                                        app.close_expanded();
                                    } else if !app.process_query.is_empty() {
                                        app.cancel_or_clear_process_filter();
                                    } else {
                                        break;
                                    }
                                }
                                KeyCode::Enter => app.toggle_expanded(),
                                KeyCode::Char('e') => app.toggle_edit_mode(),
                                KeyCode::Char(' ') => {
                                    app.toggle_pause();
                                    last_tick = Instant::now();
                                }
                                KeyCode::Char('/') => app.start_process_filter(),
                                KeyCode::Char('r') => {
                                    if app.refresh_manual() {
                                        last_tick = Instant::now();
                                    }
                                }
                                KeyCode::Char('s') => app.cycle_process_sort(),
                                KeyCode::Tab => app.toggle_panel(),
                                KeyCode::Down | KeyCode::Char('j') => app.select_next(),
                                KeyCode::Up | KeyCode::Char('k') => app.select_prev(),
                                _ => {}
                            }
                        }
                    }
                }
            }

            if last_tick.elapsed() >= refresh_interval {
                app.refresh_tick();
                last_tick = Instant::now();
            }
        }
        Ok::<(), std::io::Error>(())
    })
}
