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

/// Paneles del dashboard: facts, core, episodios. La constante evita que el `% 3` del
/// ciclado y el tamaño del array de estados se separen el día que se añada un panel.
const PANELS: usize = 3;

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
        // La misma guarda que `scroll_down`. Sin ella, en un panel vacío la flecha arriba
        // seleccionaba el índice 0 —una fila que no existe— y la flecha abajo no hacía
        // nada: dos teclas simétricas comportándose distinto sobre la misma lista vacía.
        if self.focused_len() == 0 {
            return;
        }
        let st = &mut self.states[self.focus];
        let prev = st.selected().map(|i| i.saturating_sub(1)).unwrap_or(0);
        st.select(Some(prev));
    }

    /// Traduce una tecla a lo que hay que hacer. Vivía dentro de `run_loop`, mezclada con
    /// el terminal y las consultas a la base, así que el mapa de teclas del dashboard no
    /// lo probaba nadie: para comprobar que Tab cicla había que abrir un terminal a mano.
    /// Separado, el bucle se queda con la E/S y esto se puede probar entero.
    fn on_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Action {
        match code {
            KeyCode::Char('q') | KeyCode::Esc => Action::Quit,
            KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => Action::Quit,
            KeyCode::Char('r') => Action::Reload,
            KeyCode::Tab => {
                self.focus = (self.focus + 1) % PANELS;
                Action::Continue
            }
            KeyCode::BackTab => {
                self.focus = (self.focus + PANELS - 1) % PANELS;
                Action::Continue
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll_down();
                Action::Continue
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll_up();
                Action::Continue
            }
            _ => Action::Continue,
        }
    }
}

/// Qué hacer tras una tecla. `Reload` no recarga aquí: recargar necesita el store y el
/// runtime, que son cosa del bucle.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Action {
    Continue,
    Quit,
    Reload,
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

        match app.on_key(key.code, key.modifiers) {
            Action::Quit => break,
            Action::Reload => {
                match load(&store, &session, rt) {
                    Ok(d) => {
                        app.data = Some(d);
                        app.error = None;
                    }
                    Err(e) => app.error = Some(e),
                }
                app.last_refresh = Instant::now();
            }
            Action::Continue => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Un `App` con paneles de longitudes distintas, que es lo que hace interesante la
    /// navegación: 3 facts, 2 core, 0 episodios.
    fn app_with(facts: usize, core: usize, episodes: usize) -> App {
        let mut app = App::new("s1".into());
        app.data = Some(DashData {
            stats: MnemosStats {
                facts: facts as i64,
                core_memories: core as i64,
                episodes: episodes as i64,
                brain_notes: 0,
                vector_items: 0,
            },
            facts: (0..facts)
                .map(|i| Fact::new(format!("s{i}"), "p", "o"))
                .collect(),
            core: (0..core).map(core_memory).collect(),
            episodes: (0..episodes)
                .map(|i| Episode::new("s1", mnemos::Role::User, format!("ep {i}")))
                .collect(),
        });
        app
    }

    /// `CoreMemory` no tiene constructor público: se arma a mano, que para un fixture de
    /// navegación da igual — solo se cuentan.
    fn core_memory(i: usize) -> CoreMemory {
        // Sin depender de `chrono` en el CLI: se toma la fecha de un episodio recién
        // creado, que es exactamente `Utc::now()` por dentro.
        let now = Episode::new("s1", mnemos::Role::User, "t").created_at;
        CoreMemory {
            id: format!("c{i}"),
            category: "cat".into(),
            content: format!("core {i}"),
            importance: 0.9,
            created_at: now,
            updated_at: now,
            source_session: None,
            source_agent: "test".into(),
            trust_level: 1.0,
        }
    }

    fn press(app: &mut App, code: KeyCode) -> Action {
        app.on_key(code, KeyModifiers::NONE)
    }

    #[test]
    fn tab_cicla_los_tres_paneles_y_vuelve() {
        let mut app = app_with(3, 2, 1);
        assert_eq!(app.focus, 0);
        for expected in [1, 2, 0] {
            assert_eq!(press(&mut app, KeyCode::Tab), Action::Continue);
            assert_eq!(app.focus, expected);
        }
    }

    /// Shift-Tab tiene que ir hacia atrás, incluido el salto del primero al último.
    /// Escrito como `(focus + 2) % 3`, un panel más lo habría roto en silencio.
    #[test]
    fn shift_tab_cicla_al_reves() {
        let mut app = app_with(3, 2, 1);
        for expected in [2, 1, 0] {
            press(&mut app, KeyCode::BackTab);
            assert_eq!(app.focus, expected);
        }
    }

    #[test]
    fn bajar_se_detiene_en_el_ultimo_y_subir_en_el_primero() {
        let mut app = app_with(3, 2, 1);
        for _ in 0..10 {
            press(&mut app, KeyCode::Down);
        }
        assert_eq!(
            app.states[0].selected(),
            Some(2),
            "3 facts: el último es el índice 2"
        );
        for _ in 0..10 {
            press(&mut app, KeyCode::Up);
        }
        assert_eq!(app.states[0].selected(), Some(0));
    }

    /// Cada panel recuerda su propia posición: moverse en uno no arrastra a los otros.
    #[test]
    fn cada_panel_guarda_su_seleccion() {
        let mut app = app_with(3, 2, 1);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        assert_eq!(app.states[0].selected(), Some(1));

        press(&mut app, KeyCode::Tab); // → core
        press(&mut app, KeyCode::Down);
        assert_eq!(app.states[1].selected(), Some(0));
        assert_eq!(app.states[0].selected(), Some(1), "facts no se movió");
    }

    /// El caso que estaba asimétrico: en un panel vacío, abajo no hacía nada y arriba
    /// seleccionaba una fila inexistente.
    #[test]
    fn un_panel_vacio_no_selecciona_nada_con_ninguna_tecla() {
        let mut app = app_with(3, 2, 0);
        app.focus = 2; // episodios: vacío
        press(&mut app, KeyCode::Down);
        assert_eq!(app.states[2].selected(), None);
        press(&mut app, KeyCode::Up);
        assert_eq!(
            app.states[2].selected(),
            None,
            "arriba tampoco puede inventar una fila"
        );
    }

    /// Sin datos cargados todavía (el primer fotograma, antes de la primera consulta)
    /// ninguna tecla de navegación puede seleccionar nada ni entrar en pánico.
    #[test]
    fn sin_datos_la_navegacion_no_revienta() {
        let mut app = App::new("s1".into());
        assert!(app.data.is_none());
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.states[app.focus].selected(), None);
    }

    #[test]
    fn q_esc_y_ctrl_c_salen() {
        let mut app = app_with(1, 1, 1);
        assert_eq!(press(&mut app, KeyCode::Char('q')), Action::Quit);
        assert_eq!(press(&mut app, KeyCode::Esc), Action::Quit);
        assert_eq!(
            app.on_key(KeyCode::Char('c'), KeyModifiers::CONTROL),
            Action::Quit
        );
        assert_eq!(
            press(&mut app, KeyCode::Char('c')),
            Action::Continue,
            "una `c` sin Control no cierra el dashboard"
        );
    }

    #[test]
    fn r_pide_recarga_y_las_teclas_desconocidas_no_hacen_nada() {
        let mut app = app_with(1, 1, 1);
        assert_eq!(press(&mut app, KeyCode::Char('r')), Action::Reload);
        assert_eq!(press(&mut app, KeyCode::Char('z')), Action::Continue);
        assert_eq!(app.focus, 0, "una tecla desconocida no mueve el foco");
    }

    /// vim y flechas tienen que hacer lo mismo, que es lo que promete el pie de página.
    #[test]
    fn jk_navegan_igual_que_las_flechas() {
        let mut a = app_with(3, 2, 1);
        let mut b = app_with(3, 2, 1);
        press(&mut a, KeyCode::Down);
        press(&mut b, KeyCode::Char('j'));
        assert_eq!(a.states[0].selected(), b.states[0].selected());
        press(&mut a, KeyCode::Up);
        press(&mut b, KeyCode::Char('k'));
        assert_eq!(a.states[0].selected(), b.states[0].selected());
    }
}
