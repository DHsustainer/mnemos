//! Interactive TUI dashboard: live view of memory stats, facts, core memories,
//! and recent hot episodes. Refreshes every 5 seconds; arrow keys to scroll.

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use mnemos::{CoreMemory, Episode, Fact, MnemosStats};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph},
    Frame, Terminal,
};
use std::io;
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

const REFRESH_SECS: u64 = 5;
const POLL_MS: u64 = 100;

// ── data ─────────────────────────────────────────────────────────────────────

struct DashData {
    stats: MnemosStats,
    facts: Vec<Fact>,
    core: Vec<CoreMemory>,
    episodes: Vec<Episode>,
}

// ── app state ─────────────────────────────────────────────────────────────────

struct App {
    data: Option<DashData>,
    session: String,
    focus: usize, // 0=facts 1=core 2=episodes
    states: [ListState; 3],
    error: Option<String>,
    last_refresh: Instant,
}

impl App {
    fn new(session: String) -> Self {
        Self {
            data: None,
            session,
            focus: 0,
            states: [
                ListState::default(),
                ListState::default(),
                ListState::default(),
            ],
            error: None,
            last_refresh: Instant::now() - Duration::from_secs(REFRESH_SECS + 1),
        }
    }

    fn focused_len(&self) -> usize {
        let Some(d) = &self.data else { return 0 };
        match self.focus {
            0 => d.facts.len(),
            1 => d.core.len(),
            _ => d.episodes.len(),
        }
    }

    fn scroll_down(&mut self) {
        let len = self.focused_len();
        if len == 0 {
            return;
        }
        let st = &mut self.states[self.focus];
        let next = st.selected().map(|i| (i + 1).min(len - 1)).unwrap_or(0);
        st.select(Some(next));
    }

    fn scroll_up(&mut self) {
        let st = &mut self.states[self.focus];
        let prev = st.selected().map(|i| i.saturating_sub(1)).unwrap_or(0);
        st.select(Some(prev));
    }
}

// ── entry point ───────────────────────────────────────────────────────────────

pub async fn run(store: mnemos::Mnemos, session: String) -> anyhow::Result<()> {
    tokio::task::block_in_place(|| {
        let rt = Handle::current();
        run_blocking(store, session, &rt)
    })
}

fn run_blocking(store: mnemos::Mnemos, session: String, rt: &Handle) -> anyhow::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = run_loop(&mut terminal, store, session, rt);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

// ── data loader ───────────────────────────────────────────────────────────────

fn load(store: &mnemos::Mnemos, session: &str, rt: &Handle) -> Result<DashData, String> {
    rt.block_on(async {
        let stats = store.stats().await.map_err(|e| e.to_string())?;
        // Cap lists to keep the UI responsive
        let facts = store.warm().all().await.map_err(|e| e.to_string())?;
        let core = store
            .cold()
            .list_core(None)
            .await
            .map_err(|e| e.to_string())?;
        let episodes = store
            .hot()
            .recent(session, 100)
            .await
            .map_err(|e| e.to_string())?;
        Ok::<_, String>(DashData {
            stats,
            facts,
            core,
            episodes,
        })
    })
}

// ── event loop ────────────────────────────────────────────────────────────────

fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    store: mnemos::Mnemos,
    session: String,
    rt: &Handle,
) -> anyhow::Result<()> {
    let mut app = App::new(session.clone());

    // Initial load
    match load(&store, &session, rt) {
        Ok(d) => app.data = Some(d),
        Err(e) => app.error = Some(e),
    }
    app.last_refresh = Instant::now();

    loop {
        terminal.draw(|f| render(f, &mut app))?;

        // Auto-refresh
        if app.last_refresh.elapsed() >= Duration::from_secs(REFRESH_SECS) {
            match load(&store, &session, rt) {
                Ok(d) => {
                    app.data = Some(d);
                    app.error = None;
                }
                Err(e) => app.error = Some(e),
            }
            app.last_refresh = Instant::now();
        }

        if !event::poll(Duration::from_millis(POLL_MS))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => break,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            KeyCode::Char('r') => {
                match load(&store, &session, rt) {
                    Ok(d) => {
                        app.data = Some(d);
                        app.error = None;
                    }
                    Err(e) => app.error = Some(e),
                }
                app.last_refresh = Instant::now();
            }
            KeyCode::Tab => app.focus = (app.focus + 1) % 3,
            KeyCode::BackTab => app.focus = (app.focus + 2) % 3,
            KeyCode::Down | KeyCode::Char('j') => app.scroll_down(),
            KeyCode::Up | KeyCode::Char('k') => app.scroll_up(),
            _ => {}
        }
    }
    Ok(())
}

// ── rendering ─────────────────────────────────────────────────────────────────

fn panel_block(title: &str, count: usize, focused: bool) -> Block<'static> {
    let border_style = if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    Block::default()
        .borders(Borders::ALL)
        .border_type(if focused {
            BorderType::Double
        } else {
            BorderType::Rounded
        })
        .border_style(border_style)
        .title(format!(" {title} ({count}) "))
}

fn render(f: &mut Frame, app: &mut App) {
    let area = f.area();

    let outer = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3), // header
            Constraint::Min(0),    // main
            Constraint::Length(1), // footer
        ])
        .split(area);

    render_header(f, app, outer[0]);
    render_main(f, app, outer[1]);
    render_footer(f, outer[2]);
}

fn render_header(f: &mut Frame, app: &App, area: Rect) {
    let stats_line = if let Some(d) = &app.data {
        format!(
            " facts: {}  core: {}  episodes: {}  notes: {}  vectors: {} ",
            d.stats.facts,
            d.stats.core_memories,
            d.stats.episodes,
            d.stats.brain_notes,
            d.stats.vector_items,
        )
    } else if let Some(e) = &app.error {
        format!(" error: {e} ")
    } else {
        " loading… ".to_string()
    };

    let secs_ago = app.last_refresh.elapsed().as_secs();
    let refresh_label = if secs_ago < 2 {
        "just now".to_string()
    } else {
        format!("{secs_ago}s ago")
    };

    let header = Paragraph::new(stats_line).block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(format!(" Mnemos — session: {} ", app.session))
            .title_bottom(format!(" refreshed {refresh_label}  ")),
    );
    f.render_widget(header, area);
}

fn render_main(f: &mut Frame, app: &mut App, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage(40),
            Constraint::Percentage(30),
            Constraint::Percentage(30),
        ])
        .split(area);

    render_facts(f, app, cols[0]);
    render_core(f, app, cols[1]);
    render_episodes(f, app, cols[2]);
}

fn render_facts(f: &mut Frame, app: &mut App, area: Rect) {
    let items: Vec<ListItem> = app
        .data
        .as_ref()
        .map(|d| {
            d.facts
                .iter()
                .map(|fact| {
                    let conf = format!("{:.2}", fact.confidence);
                    ListItem::new(format!(
                        "{} {} {}  ({})",
                        fact.subject, fact.predicate, fact.object, conf
                    ))
                })
                .collect()
        })
        .unwrap_or_default();

    let count = items.len();
    let block = panel_block("Facts", count, app.focus == 0);
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("► ");
    f.render_stateful_widget(list, area, &mut app.states[0]);
}

fn render_core(f: &mut Frame, app: &mut App, area: Rect) {
    let items: Vec<ListItem> = app
        .data
        .as_ref()
        .map(|d| {
            d.core
                .iter()
                .map(|c| {
                    let first_line: String = c
                        .content
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(50)
                        .collect();
                    ListItem::new(format!("[{}] {}", c.category, first_line))
                })
                .collect()
        })
        .unwrap_or_default();

    let count = items.len();
    let block = panel_block("Core", count, app.focus == 1);
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("► ");
    f.render_stateful_widget(list, area, &mut app.states[1]);
}

fn render_episodes(f: &mut Frame, app: &mut App, area: Rect) {
    let items: Vec<ListItem> = app
        .data
        .as_ref()
        .map(|d| {
            d.episodes
                .iter()
                .rev()
                .map(|ep| {
                    let role = ep.role.as_str();
                    let first: String = ep
                        .content
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(55)
                        .collect();
                    let ts = ep.created_at.format("%H:%M:%S");
                    ListItem::new(format!("[{ts}] {role}: {first}"))
                })
                .collect()
        })
        .unwrap_or_default();

    let count = items.len();
    let block = panel_block("Episodes", count, app.focus == 2);
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::default().add_modifier(Modifier::REVERSED))
        .highlight_symbol("► ");
    f.render_stateful_widget(list, area, &mut app.states[2]);
}

fn render_footer(f: &mut Frame, area: Rect) {
    let footer = Paragraph::new(" tab/shift-tab:focus  ↑↓ or j/k:scroll  r:refresh  q:quit")
        .style(Style::default().fg(Color::DarkGray));
    f.render_widget(footer, area);
}
