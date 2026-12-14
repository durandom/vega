use crate::{
    model::{Model, View},
    network::{self, Command, Update},
};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Paragraph, Row, Table, TableState},
    Frame,
};
use std::{
    io::{self, IsTerminal},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        ratatui::restore();
    }
}

pub fn run(host: Option<&str>) -> io::Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other(
            "interactive stdin and stdout are required",
        ));
    }
    let path = vega_api::endpoint()?;
    // Ratatui installs a panic hook before touching the terminal. The guard
    // also restores on ordinary errors and during unwinding.
    let _restore = Restore;
    let mut terminal = ratatui::try_init()?;
    let (commands, updates) = network::spawn(path, host.map(String::from));
    let result = (|| {
        let mut model = Model::default();
        let mut dirty = true;
        let mut epoch = 0;
        loop {
            let mut receipt = None;
            // One update per frame: every toast is actually drawn before ack,
            // even when several arrive together on the same connection.
            if let Ok(update) = updates.try_recv() {
                dirty |= match update {
                    Update::Connected(current) => {
                        epoch = current;
                        model.connected = true;
                        model.status = "connected".into();
                        true
                    }
                    Update::Disconnected => model.disconnected(),
                    Update::Section(section, value) => model.replace(section, value),
                    Update::Failed(section, error) => model.failed(section, error),
                    Update::Status(message) => {
                        let changed = model.status != message;
                        model.status = message;
                        changed
                    }
                    Update::Toast {
                        epoch,
                        request,
                        message,
                    } => {
                        model.status = message;
                        receipt = Some((epoch, request));
                        true
                    }
                };
            }
            let mut shown = false;
            if dirty {
                terminal.draw(|frame| {
                    shown = render(frame, &model);
                })?;
                dirty = false;
            }
            if let Some((epoch, request)) = receipt {
                let _ = commands.send(Command::ToastDone {
                    epoch,
                    request,
                    shown,
                });
            }
            if !event::poll(Duration::from_millis(20))? {
                continue;
            }
            match event::read()? {
                Event::Resize(_, _) => dirty = true,
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    let at = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis() as u64;
                    let _ = commands.send(Command::Human(at));
                    if key.code == KeyCode::Char('c')
                        && key.modifiers.contains(KeyModifiers::CONTROL)
                    {
                        break;
                    }
                    if !model.editing && key.code == KeyCode::Char('q') {
                        break;
                    }
                    if model.editing {
                        match key.code {
                            KeyCode::Esc => {
                                model.filter.clear();
                                model.editing = false;
                            }
                            KeyCode::Enter => model.editing = false,
                            KeyCode::Backspace => {
                                model.filter.pop();
                            }
                            KeyCode::Char(c) if !c.is_control() => model.filter.push(c),
                            _ => {}
                        }
                        model.selected = 0;
                    } else {
                        match key.code {
                            KeyCode::Tab => {
                                let index =
                                    View::ALL.iter().position(|v| *v == model.view).unwrap();
                                model.switch(View::ALL[(index + 1) % 4]);
                            }
                            KeyCode::Char(c @ '1'..='4') => {
                                model.switch(View::ALL[(c as u8 - b'1') as usize])
                            }
                            KeyCode::Down | KeyCode::Char('j') => {
                                model.selected = model.selected.saturating_add(1);
                                model.clamp();
                            }
                            KeyCode::Up | KeyCode::Char('k') => {
                                model.selected = model.selected.saturating_sub(1)
                            }
                            KeyCode::Char('/') => model.editing = true,
                            KeyCode::Esc => {
                                model.filter.clear();
                                model.selected = 0;
                            }
                            KeyCode::Enter | KeyCode::Char('f')
                                if model.view == View::Terminals =>
                            {
                                if model.connected {
                                    if let Some(row) = model.rows().get(model.selected) {
                                        let _ = commands.send(Command::Focus {
                                            epoch,
                                            terminal: row.id.clone(),
                                        });
                                        model.status = format!("focus {}: requested", row.id);
                                    }
                                } else {
                                    model.status = "vegad not reachable; focus not sent".into();
                                }
                            }
                            _ => {}
                        }
                    }
                    dirty = true;
                }
                _ => {}
            }
        }
        Ok(())
    })();
    let _ = commands.send(Command::Stop);
    result
}

pub fn render(frame: &mut Frame, model: &Model) -> bool {
    let areas = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(frame.area());
    frame.render_widget(
        Paragraph::new("vega tui  1 Terminals  2 Attention  3 Notes  4 Machines"),
        areas[0],
    );
    frame.render_widget(Paragraph::new(model.health()), areas[1]);
    let rows = model.rows();
    let (headings, widths) = match model.view {
        View::Terminals => (
            vec!["Terminal ID", "Agent", "Name", "Status", "Waiting"],
            vec![22, 12, 30, 18, 18],
        ),
        View::Attention => (
            vec!["Host", "Project", "Counts", "Details"],
            vec![15, 25, 30, 30],
        ),
        View::Notes => (
            vec!["Note ID", "Seen", "Project", "Title"],
            vec![22, 8, 25, 45],
        ),
        View::Machines => (
            vec!["Host", "Label", "Mux", "State", "Keychain"],
            vec![20, 12, 10, 43, 15],
        ),
    };
    let title = format!(
        "{}: {}{}",
        model.view.title(),
        rows.len(),
        if rows.is_empty() {
            " (no matching rows)"
        } else {
            ""
        }
    );
    let table = Table::new(
        rows.iter().map(|r| Row::new(r.cells.clone())),
        widths.into_iter().map(Constraint::Percentage),
    )
    .header(Row::new(headings).style(Style::default().add_modifier(Modifier::BOLD)))
    .block(Block::default().borders(Borders::ALL).title(title))
    .row_highlight_style(Style::default().fg(Color::Black).bg(Color::Cyan));
    let mut state =
        TableState::default().with_selected((!rows.is_empty()).then_some(model.selected));
    frame.render_stateful_widget(table, areas[2], &mut state);
    let selection = rows.get(model.selected).map_or(String::new(), |r| {
        format!(
            "Selected: {}{}",
            r.id,
            if model.view == View::Terminals {
                " | attach unavailable in API"
            } else {
                ""
            }
        )
    });
    frame.render_widget(Paragraph::new(selection), areas[3]);
    frame.render_widget(
        Paragraph::new(format!(
            "/{}{} | {}",
            model.filter,
            if model.editing { "_" } else { "" },
            model.source_status()
        )),
        areas[4],
    );
    frame.render_widget(Paragraph::new(model.status.as_str()), areas[5]);
    frame.render_widget(
        Paragraph::new("Tab/1-4 view | j/k move | / filter | f/Enter focus | q/Ctrl-C quit"),
        areas[6],
    );
    areas[5].width > 0 && areas[5].height > 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Section;
    use ratatui::{backend::TestBackend, Terminal};
    use serde_json::json;

    fn draw(model: &Model, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                render(frame, model);
            })
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn renders_all_views_empty_offline_and_small_terminal() {
        let mut model = Model {
            connected: true,
            ..Default::default()
        };
        model.replace(Section::Inventory, json!({"terminals":[{"id":{"backend":"hc","id":"t7","machine":null},"name":"worker","state":"Live","agent":{"kind":"codex","status":"working"}}]}));
        model.replace(Section::Attention, json!({"rows":[{"host":"fixture","machine":"","project":"org/project","decisions":1,"waiting_panes":[{"pane":"hc:t7","attention":"asking"}],"decision_texts":[{"question":"Review?"}]}]}));
        model.replace(
            Section::Notes,
            json!({"rows":[{"host":"fixture","id":1,"title":"Review result","unread":true}]}),
        );
        model.replace(Section::Machines, json!({"rows":[{"name":"fixture","mux_backend":"hc","vegad":"running","keychain":{"state":"unknown"}}]}));
        model.replace(Section::Health, json!({"version":"fixture","broker":"local","mux":"connected","inventory_age_ms":0,"last_loop_ms":2}));
        for (view, expected) in [
            (View::Terminals, "asking"),
            (View::Attention, "Review?"),
            (View::Notes, "Review result"),
            (View::Machines, "vegad running"),
        ] {
            model.switch(view);
            let output = draw(&model, 140, 16);
            assert!(output.contains(expected), "{view:?}: {output}");
            assert!(output.contains("Selected:"));
            draw(&model, 8, 3); // Resizing below the chrome height must not panic.
        }
        model.switch(View::Terminals);
        assert!(draw(&model, 140, 16).contains("attach unavailable in API"));
        model.status = "Ready: Review the result".into();
        assert!(draw(&model, 140, 16).contains("Ready: Review the result"));
        let mut tiny = Terminal::new(TestBackend::new(1, 1)).unwrap();
        let mut shown = true;
        tiny.draw(|f| {
            shown = render(f, &model);
        })
        .unwrap();
        assert!(!shown, "do not acknowledge an invisible toast");
        model.filter = "absent".into();
        assert!(draw(&model, 140, 16).contains("no matching rows"));
        model.disconnected();
        let output = draw(&model, 140, 16);
        assert!(output.contains("vegad not reachable"));
        assert!(!output.contains("worker"));
    }

    #[test]
    fn unchanged_snapshots_and_failure_state_do_not_need_redrawing() {
        let mut m = Model::default();
        let v = json!({"rev":"same","terminals":[]});
        assert!(m.replace(Section::Inventory, v.clone()));
        assert!(!m.replace(Section::Inventory, v));
        assert!(m.failed(Section::Inventory, "unavailable".into()));
        assert!(!m.failed(Section::Inventory, "unavailable".into()));
        assert_eq!(m.source_status(), "unavailable: unavailable");
    }

    #[test]
    fn terminal_restores_on_error_and_panic_fixture() {
        let Ok(mode) = std::env::var("VEGA_TUI_RESTORE_FIXTURE") else {
            let result = std::process::Command::new("python3")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/terminal_fixture.py"
                ))
                .arg("")
                .arg(std::env::current_exe().unwrap())
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            return;
        };
        let result = std::panic::catch_unwind(|| {
            let _restore = Restore;
            let mut terminal = ratatui::try_init().unwrap();
            terminal
                .draw(|f| f.render_widget(Paragraph::new("restore fixture"), f.area()))
                .unwrap();
            if mode == "panic" {
                panic!("scratch restore fixture");
            }
            Err::<(), _>(io::Error::other("scratch error fixture"))
        });
        assert_eq!(result.is_err(), mode == "panic");
        if mode == "error" {
            assert!(result.unwrap().is_err());
        }
    }
}
