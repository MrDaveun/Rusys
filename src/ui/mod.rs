use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    symbols,
    text::{Line, Span},
    widgets::{
        Axis, Bar, BarChart, Cell, Chart, Dataset, Gauge, GraphType,
        LegendPosition, Paragraph, RenderDirection, Row, Sparkline, Table, TableState,
    },
    Frame,
};

use crate::{
    config::{self, DashboardLayout, LayoutZone, MoveDir, PanelId},
    hardware::{HardwareCollector, HardwareInfo},
    history::{MetricsHistory, MAX_HISTORY_SAMPLES},
    network::{NetworkCollector, NetworkInfo},
    process::{self, filter_process, ProcessCollector, ProcessInfo, ProcessListInfo, ProcessSort},
    system::{self, SystemInfo},
};

mod theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ActivePanel {
    Processes,
    CpuCores,
    Disks,
    Network,
    Hardware,
}

impl ActivePanel {
    const CYCLE_ORDER: [ActivePanel; 5] = [
        Self::Processes,
        Self::CpuCores,
        Self::Disks,
        Self::Network,
        Self::Hardware,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Processes => "Processes",
            Self::CpuCores => "CPU Cores",
            Self::Disks => "Storage",
            Self::Network => "Network",
            Self::Hardware => "Hardware",
        }
    }

    fn panel_id(self) -> PanelId {
        match self {
            Self::Processes => PanelId::Processes,
            Self::CpuCores => PanelId::CpuCores,
            Self::Disks => PanelId::Disks,
            Self::Network => PanelId::Network,
            Self::Hardware => PanelId::Hardware,
        }
    }

    fn from_panel_id(panel: PanelId) -> Option<Self> {
        match panel {
            PanelId::Processes => Some(Self::Processes),
            PanelId::CpuCores => Some(Self::CpuCores),
            PanelId::Disks => Some(Self::Disks),
            PanelId::Network => Some(Self::Network),
            PanelId::Hardware => Some(Self::Hardware),
            PanelId::System => None,
        }
    }
}

pub struct AppData {
    hw_collector: HardwareCollector,
    net_collector: NetworkCollector,
    proc_collector: ProcessCollector,
    last_refresh_at: Instant,
    cpu_spark_buf: Vec<u64>,
    pub system: SystemInfo,
    pub hardware: HardwareInfo,
    pub network: NetworkInfo,
    pub processes: ProcessListInfo,
    pub history: MetricsHistory,
    pub process_sort: ProcessSort,
    pub process_query: String,
    pub is_filtering_processes: bool,
    pub is_paused: bool,
    pub cpu_table_state: TableState,
    pub process_table_state: TableState,
    pub disk_table_state: TableState,
    pub network_table_state: TableState,
    pub active_panel: ActivePanel,
    pub expanded_panel: Option<ActivePanel>,
    pub layout: DashboardLayout,
    pub config_path: Option<PathBuf>,
    pub config_path_display: String,
    pub is_editing_layout: bool,
    pub edit_target: PanelId,
    pub edit_status: String,
}

impl AppData {
    pub fn new() -> Self {
        let config_path = config::default_config_path();
        let (layout, edit_status) = config::load_or_default(config_path.as_deref());
        Self::with_layout(layout, config_path, edit_status)
    }

    pub fn with_layout(
        mut layout: DashboardLayout,
        config_path: Option<PathBuf>,
        edit_status: String,
    ) -> Self {
        layout.normalize();
        let mut hw_collector = HardwareCollector::new_deferred();
        let mut net_collector = NetworkCollector::new();
        let mut proc_collector = ProcessCollector::new();
        let process_sort = ProcessSort::Cpu;

        // Wait once across all collectors so initial CPU, process, and network deltas are valid.
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + Duration::from_millis(25));

        let system = system::collect_info();
        let (hardware, cpu_updated) = hw_collector.collect();
        let (network, net_valid) = net_collector.collect_with_status();
        let (processes, proc_cpu_updated) = proc_collector.collect_with_status(process_sort);

        let mut history = MetricsHistory::new();
        history.set_pinned_pid(processes.processes.first().map(|p| p.pid));
        history.record_valid(
            &hardware,
            cpu_updated,
            &network,
            net_valid,
            &processes,
            proc_cpu_updated,
        );

        let mut cpu_table_state = TableState::default();
        if !hardware.cpu.cores_usage.is_empty() {
            cpu_table_state.select(Some(0));
        }

        let mut process_table_state = TableState::default();
        if !processes.processes.is_empty() {
            process_table_state.select(Some(0));
        }

        let mut disk_table_state = TableState::default();
        if !hardware.disks.is_empty() {
            disk_table_state.select(Some(0));
        }

        let mut network_table_state = TableState::default();
        if !network.interfaces.is_empty() {
            network_table_state.select(Some(0));
        }

        let config_path_display = config::display_config_path(config_path.as_deref());

        let mut app = Self {
            hw_collector,
            net_collector,
            proc_collector,
            last_refresh_at: Instant::now(),
            cpu_spark_buf: Vec::with_capacity(MAX_HISTORY_SAMPLES),
            system,
            hardware,
            network,
            processes,
            history,
            process_sort,
            process_query: String::new(),
            is_filtering_processes: false,
            is_paused: false,
            cpu_table_state,
            process_table_state,
            disk_table_state,
            network_table_state,
            active_panel: ActivePanel::Processes,
            expanded_panel: None,
            layout,
            config_path,
            config_path_display,
            is_editing_layout: false,
            edit_target: PanelId::Processes,
            edit_status,
        };
        app.ensure_valid_active_panel();
        app
    }

    pub fn filtered_processes(&self) -> Vec<&ProcessInfo> {
        filter_process(&self.processes.processes, &self.process_query)
    }

    fn filtered_process_count(&self) -> usize {
        self.filtered_processes().len()
    }

    fn sync_pinned_pid(&mut self) {
        let pinned = self.process_table_state.selected().and_then(|idx| {
            filter_process(&self.processes.processes, &self.process_query)
                .get(idx)
                .map(|p| p.pid)
        });
        self.history.set_pinned_pid(pinned);
    }

    fn clamp_all_tables(&mut self) {
        let visible_proc_count = self.filtered_process_count();
        clamp_table_state(&mut self.cpu_table_state, self.hardware.cpu.cores_usage.len());
        clamp_table_state(&mut self.process_table_state, visible_proc_count);
        clamp_table_state(&mut self.disk_table_state, self.hardware.disks.len());
        clamp_table_state(&mut self.network_table_state, self.network.interfaces.len());
    }

    fn perform_full_refresh(&mut self) {
        self.system.uptime = sysinfo::System::uptime();
        let (hardware, cpu_updated) = self.hw_collector.collect();
        let (network, net_valid) = self.net_collector.collect_with_status();
        let (processes, proc_cpu_updated) =
            self.proc_collector.collect_with_status(self.process_sort);

        self.hardware = hardware;
        self.network = network;
        self.processes = processes;
        self.sync_pinned_pid();
        self.history.record_valid(
            &self.hardware,
            cpu_updated,
            &self.network,
            net_valid,
            &self.processes,
            proc_cpu_updated,
        );
        self.last_refresh_at = Instant::now();
        self.clamp_all_tables();
    }

    pub fn refresh_tick(&mut self) {
        if self.is_paused {
            return;
        }
        if self.last_refresh_at.elapsed() < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            return;
        }
        self.perform_full_refresh();
    }

    pub fn refresh_manual(&mut self) -> bool {
        if self.last_refresh_at.elapsed() < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            return false;
        }

        if self.is_paused {
            self.system.uptime = sysinfo::System::uptime();
            self.hw_collector.refresh_memory_and_disks();
            self.hardware = self.hw_collector.snapshot();
            self.processes = self.proc_collector.collect_memory_only(self.process_sort);
            self.last_refresh_at = Instant::now();
            self.clamp_all_tables();
            return true;
        }

        self.perform_full_refresh();
        true
    }

    pub fn toggle_pause(&mut self) {
        self.is_paused = !self.is_paused;
        if !self.is_paused {
            self.hw_collector.reset_cpu_baseline();
            self.net_collector.reset_baseline();
            self.proc_collector.reset_baseline();
            self.last_refresh_at = Instant::now();
        }
    }

    pub fn toggle_expanded(&mut self) {
        if self.expanded_panel.is_some() {
            self.expanded_panel = None;
        } else if self.layout.is_visible(self.active_panel.panel_id()) {
            self.expanded_panel = Some(self.active_panel);
        }
    }

    pub fn close_expanded(&mut self) {
        self.expanded_panel = None;
    }

    pub fn toggle_edit_mode(&mut self) {
        if self.is_editing_layout {
            self.exit_edit_mode();
        } else {
            self.expanded_panel = None;
            self.is_filtering_processes = false;
            self.is_editing_layout = true;
            self.edit_target = self.active_panel.panel_id();
        }
    }

    pub fn exit_edit_mode(&mut self) {
        self.is_editing_layout = false;
        self.ensure_valid_active_panel();
    }

    pub fn edit_select_next(&mut self) {
        let idx = self.edit_target.index();
        self.edit_target = PanelId::ALL[(idx + 1) % PanelId::ALL.len()];
    }

    pub fn edit_select_prev(&mut self) {
        let idx = self.edit_target.index();
        let prev = if idx == 0 { PanelId::ALL.len() - 1 } else { idx - 1 };
        self.edit_target = PanelId::ALL[prev];
    }

    pub fn edit_select_number(&mut self, num: usize) {
        if let Some(panel) = PanelId::from_number(num) {
            self.edit_target = panel;
        }
    }

    pub fn edit_toggle_visibility(&mut self) {
        match self.layout.toggle_visible(self.edit_target) {
            Ok(now_visible) => {
                let verb = if now_visible { "Shown" } else { "Hidden" };
                self.persist_layout(&format!("{} {} — saved", verb, self.edit_target.label()));
                self.ensure_valid_active_panel();
            }
            Err(msg) => {
                self.edit_status = msg.to_string();
            }
        }
    }

    pub fn edit_move(&mut self, dir: MoveDir) {
        match self.layout.move_panel(self.edit_target, dir) {
            Ok(true) => {
                self.persist_layout(&format!("Moved {} — saved", self.edit_target.label()));
            }
            Ok(false) => {
                self.edit_status = "Already at edge of layout".to_string();
            }
            Err(msg) => {
                self.edit_status = msg.to_string();
            }
        }
    }

    pub fn edit_toggle_borders(&mut self) {
        let rounded = self.layout.toggle_rounded_borders();
        let label = if rounded {
            "Rounded borders ON — saved"
        } else {
            "Square borders ON — saved"
        };
        self.persist_layout(label);
    }

    pub fn edit_reset_layout(&mut self) {
        self.layout = DashboardLayout::default();
        self.persist_layout("Reset to default — saved");
        self.ensure_valid_active_panel();
    }

    fn persist_layout(&mut self, ok_msg: &str) {
        match config::save_to_path(self.config_path.as_deref(), &self.layout) {
            Ok(()) => self.edit_status = ok_msg.to_string(),
            Err(err) => self.edit_status = err,
        }
    }

    fn ensure_valid_active_panel(&mut self) {
        if self.layout.is_visible(self.active_panel.panel_id()) {
            return;
        }
        if let Some(first_visible) = self
            .layout
            .all_visible_ordered()
            .into_iter()
            .find_map(ActivePanel::from_panel_id)
        {
            self.active_panel = first_visible;
        }
    }

    pub fn cycle_process_sort(&mut self) {
        self.process_sort = self.process_sort.next();
        process::sort_processes(&mut self.processes.processes, self.process_sort);
        let visible_proc_count = self.filtered_process_count();
        clamp_table_state(&mut self.process_table_state, visible_proc_count);
    }

    pub fn start_process_filter(&mut self) {
        if !self.layout.is_visible(PanelId::Processes) {
            return;
        }
        self.is_filtering_processes = true;
        self.active_panel = ActivePanel::Processes;
        if self.expanded_panel.is_some() {
            self.expanded_panel = Some(ActivePanel::Processes);
        }
    }

    pub fn finish_process_filter(&mut self) {
        self.is_filtering_processes = false;
    }

    pub fn cancel_or_clear_process_filter(&mut self) {
        self.process_query.clear();
        self.is_filtering_processes = false;
        let visible_proc_count = self.filtered_process_count();
        clamp_table_state(&mut self.process_table_state, visible_proc_count);
    }

    pub fn push_filter_char(&mut self, c: char) {
        self.process_query.push(c);
        let visible_proc_count = self.filtered_process_count();
        if visible_proc_count == 0 {
            self.process_table_state.select(None);
        } else {
            self.process_table_state.select(Some(0));
        }
    }

    pub fn pop_filter_char(&mut self) {
        self.process_query.pop();
        let visible_proc_count = self.filtered_process_count();
        clamp_table_state(&mut self.process_table_state, visible_proc_count);
    }

    pub fn toggle_panel(&mut self) {
        let current_idx = ActivePanel::CYCLE_ORDER
            .iter()
            .position(|&p| p == self.active_panel)
            .unwrap_or(0);
        for offset in 1..=ActivePanel::CYCLE_ORDER.len() {
            let candidate =
                ActivePanel::CYCLE_ORDER[(current_idx + offset) % ActivePanel::CYCLE_ORDER.len()];
            if self.layout.is_visible(candidate.panel_id()) {
                self.active_panel = candidate;
                break;
            }
        }
        if self.expanded_panel.is_some() {
            self.expanded_panel = Some(self.active_panel);
        }
    }

    pub fn select_next(&mut self) {
        match self.active_panel {
            ActivePanel::Processes => {
                let len = self.filtered_process_count();
                step_next(&mut self.process_table_state, len);
            }
            ActivePanel::CpuCores => {
                step_next(&mut self.cpu_table_state, self.hardware.cpu.cores_usage.len())
            }
            ActivePanel::Disks => step_next(&mut self.disk_table_state, self.hardware.disks.len()),
            ActivePanel::Network => {
                step_next(&mut self.network_table_state, self.network.interfaces.len())
            }
            ActivePanel::Hardware => {}
        }
    }

    pub fn select_prev(&mut self) {
        match self.active_panel {
            ActivePanel::Processes => {
                let len = self.filtered_process_count();
                step_prev(&mut self.process_table_state, len);
            }
            ActivePanel::CpuCores => {
                step_prev(&mut self.cpu_table_state, self.hardware.cpu.cores_usage.len())
            }
            ActivePanel::Disks => step_prev(&mut self.disk_table_state, self.hardware.disks.len()),
            ActivePanel::Network => {
                step_prev(&mut self.network_table_state, self.network.interfaces.len())
            }
            ActivePanel::Hardware => {}
        }
    }
}

fn clamp_table_state(state: &mut TableState, len: usize) {
    if len == 0 {
        state.select(None);
    } else if let Some(selected) = state.selected() {
        if selected >= len {
            state.select(Some(len - 1));
        }
    } else {
        state.select(Some(0));
    }
}

fn step_next(state: &mut TableState, len: usize) {
    if len == 0 {
        return;
    }
    let next = match state.selected() {
        Some(i) if i + 1 < len => i + 1,
        _ => 0,
    };
    state.select(Some(next));
}

fn step_prev(state: &mut TableState, len: usize) {
    if len == 0 {
        return;
    }
    let prev = match state.selected() {
        Some(0) | None => len - 1,
        Some(i) => i - 1,
    };
    state.select(Some(prev));
}

pub fn draw(frame: &mut Frame, app: &mut AppData) {
    let area = frame.area();

    if !app.is_editing_layout {
        if let Some(panel) = app.expanded_panel {
            let root = Layout::vertical([
                Constraint::Length(3),
                Constraint::Min(10),
                Constraint::Length(1),
            ])
            .split(area);

            render_header(frame, root[0], app);
            render_expanded_sector(frame, root[1], app, panel);
            render_footer(frame, root[2], app);
            return;
        }
    }

    let root = if app.is_editing_layout {
        Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(4),
            Constraint::Length(1),
        ])
        .split(area)
    } else {
        Layout::vertical([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(1),
        ])
        .split(area)
    };

    render_header(frame, root[0], app);

    let body_area = root[1];
    app.history.cpu_usage.fill_u64(&mut app.cpu_spark_buf);

    let top_vis = app.layout.visible_in(LayoutZone::TopRow);
    let left_vis = app.layout.visible_in(LayoutZone::BottomLeft);
    let right_vis = app.layout.visible_in(LayoutZone::BottomRight);

    if area.width >= 100 {
        let has_top = !top_vis.is_empty();
        let has_bottom = !left_vis.is_empty() || !right_vis.is_empty();

        let (top_area, bottom_area) = match (has_top, has_bottom) {
            (true, true) => {
                let top_height = if body_area.height >= 19 {
                    13
                } else {
                    (body_area.height / 2).max(5)
                };
                let bands = Layout::vertical([Constraint::Length(top_height), Constraint::Min(3)])
                    .split(body_area);
                (Some(bands[0]), Some(bands[1]))
            }
            (true, false) => (Some(body_area), None),
            (false, true) => (None, Some(body_area)),
            (false, false) => (None, None),
        };

        if let Some(top_rect) = top_area {
            let constraints = if top_vis.as_slice()
                == [PanelId::System, PanelId::Hardware, PanelId::CpuCores]
            {
                vec![
                    Constraint::Percentage(28),
                    Constraint::Percentage(42),
                    Constraint::Percentage(30),
                ]
            } else {
                vec![Constraint::Ratio(1, top_vis.len() as u32); top_vis.len()]
            };
            let cols = Layout::horizontal(constraints).split(top_rect);
            for (slot, &panel_id) in cols.iter().zip(&top_vis) {
                render_panel_by_id(frame, *slot, panel_id, app);
            }
        }

        if let Some(bottom_rect) = bottom_area {
            let (left_area, right_area) = match (!left_vis.is_empty(), !right_vis.is_empty()) {
                (true, true) => {
                    let cols =
                        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                            .split(bottom_rect);
                    (Some(cols[0]), Some(cols[1]))
                }
                (true, false) => (Some(bottom_rect), None),
                (false, true) => (None, Some(bottom_rect)),
                (false, false) => (None, None),
            };

            if let Some(left_rect) = left_area {
                render_zone_stack(frame, left_rect, &left_vis, app);
            }
            if let Some(right_rect) = right_area {
                render_zone_stack(frame, right_rect, &right_vis, app);
            }
        }
    } else {
        let ordered = app.layout.all_visible_ordered();
        if !ordered.is_empty() {
            let constraints = vec![Constraint::Ratio(1, ordered.len() as u32); ordered.len()];
            let stack = Layout::vertical(constraints).split(body_area);
            for (slot, &panel_id) in stack.iter().zip(&ordered) {
                render_panel_by_id(frame, *slot, panel_id, app);
            }
        }
    }

    if app.is_editing_layout {
        render_edit_dock(frame, root[2], app);
        render_footer(frame, root[3], app);
    } else {
        render_footer(frame, root[2], app);
    }
}

fn render_zone_stack(frame: &mut Frame, area: Rect, panels: &[PanelId], app: &mut AppData) {
    if panels.is_empty() {
        return;
    }
    let constraints = if panels == [PanelId::Disks, PanelId::Network] {
        vec![Constraint::Percentage(46), Constraint::Percentage(54)]
    } else {
        vec![Constraint::Ratio(1, panels.len() as u32); panels.len()]
    };
    let stack = Layout::vertical(constraints).split(area);
    for (slot, &panel_id) in stack.iter().zip(panels) {
        render_panel_by_id(frame, *slot, panel_id, app);
    }
}

fn render_panel_by_id(frame: &mut Frame, area: Rect, panel_id: PanelId, app: &mut AppData) {
    let is_active =
        !app.is_editing_layout && ActivePanel::from_panel_id(panel_id) == Some(app.active_panel);
    let is_edit_selected = app.is_editing_layout && app.edit_target == panel_id;
    let rounded = app.layout.rounded_borders;

    match panel_id {
        PanelId::System => render_system(
            frame,
            area,
            &app.system,
            app.processes.total_count,
            is_edit_selected,
            rounded,
        ),
        PanelId::Hardware => render_hardware(
            frame,
            area,
            &app.hardware,
            &app.cpu_spark_buf,
            is_active,
            is_edit_selected,
            rounded,
        ),
        PanelId::CpuCores => render_cpu_cores(
            frame,
            area,
            &app.hardware,
            &mut app.cpu_table_state,
            is_active,
            is_edit_selected,
            rounded,
        ),
        PanelId::Processes => {
            let filtered_procs = filter_process(&app.processes.processes, &app.process_query);
            render_processes(
                frame,
                area,
                &filtered_procs,
                app.processes.total_count,
                app.process_sort,
                &app.process_query,
                app.is_filtering_processes,
                &mut app.process_table_state,
                is_active,
                is_edit_selected,
                rounded,
            );
        }
        PanelId::Disks => render_disks(
            frame,
            area,
            &app.hardware,
            &mut app.disk_table_state,
            is_active,
            is_edit_selected,
            rounded,
        ),
        PanelId::Network => render_network(
            frame,
            area,
            &app.network,
            &app.history,
            &mut app.network_table_state,
            is_active,
            is_edit_selected,
            rounded,
        ),
    }
}

fn render_edit_dock(frame: &mut Frame, area: Rect, app: &AppData) {
    let rounded = app.layout.rounded_borders;
    let border_state = if rounded { "Rounded" } else { "Square" };
    let border_style = if rounded {
        Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Gray).add_modifier(Modifier::BOLD)
    };
    let dock_block = |title: &'static str| {
        theme::base_block(rounded)
            .border_style(Style::default().fg(Color::Yellow))
            .title(Span::styled(
                title,
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ))
    };

    let build_panel_spans = |compact: bool| -> Vec<Span<'static>> {
        let mut spans = vec![Span::raw(if compact { " " } else { "  " })];
        for (idx, panel) in PanelId::ALL.iter().copied().enumerate() {
            if idx > 0 {
                spans.push(Span::raw(if compact { " " } else { "  " }));
            }
            let is_target = panel == app.edit_target;
            let is_vis = app.layout.is_visible(panel);
            let mark = if is_vis { "✓" } else { "✗" };
            let token = if is_target {
                format!(" {} {} {} ", panel.number(), panel.short_label(), mark)
            } else {
                format!("{} {} {}", panel.number(), panel.short_label(), mark)
            };

            let style = if is_target {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else if is_vis {
                Style::default().fg(Color::White)
            } else {
                Style::default().fg(Color::DarkGray)
            };

            spans.push(Span::styled(token, style));
        }
        spans
    };

    if area.width >= 104 {
        let cols = Layout::horizontal([Constraint::Percentage(64), Constraint::Percentage(36)])
            .spacing(1)
            .split(area);

        let status_max = cols[0].width.saturating_sub(4) as usize;
        let status_text = truncate_chars(&app.edit_status, status_max);
        let panels_compact = cols[0].width.saturating_sub(2) < 62;
        let panels_widget = Paragraph::new(vec![
            Line::from(build_panel_spans(panels_compact)),
            Line::from(vec![
                Span::raw("  "),
                Span::styled(status_text, Style::default().fg(Color::Gray)),
            ]),
        ])
        .block(dock_block(" Edit: Panels "));
        frame.render_widget(panels_widget, cols[0]);

        let file_prefix = " File      ";
        let file_max = (cols[1].width.saturating_sub(2) as usize)
            .saturating_sub(file_prefix.chars().count());
        let file_text = truncate_chars(&app.config_path_display, file_max);
        let style_widget = Paragraph::new(vec![
            Line::from(vec![
                Span::styled(" Borders   ", Style::default().fg(Color::Gray)),
                Span::styled(border_state, border_style),
                Span::raw("   "),
                Span::styled(
                    "[b]",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(file_prefix, Style::default().fg(Color::Gray)),
                Span::styled(file_text, theme::muted()),
            ]),
        ])
        .block(dock_block(" Style "));
        frame.render_widget(style_widget, cols[1]);
    } else {
        let inner_w = area.width.saturating_sub(2) as usize;
        let status_line = format!(" Borders: {} [b]  ·  {}", border_state, app.edit_status);
        let compact_widget = Paragraph::new(vec![
            Line::from(build_panel_spans(true)),
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    truncate_chars(&status_line, inner_w.saturating_sub(1)),
                    Style::default().fg(Color::Gray),
                ),
            ]),
        ])
        .block(dock_block(" Edit Layout "));
        frame.render_widget(compact_widget, area);
    }
}

fn render_header(frame: &mut Frame, area: Rect, app: &AppData) {
    let raw_hostname = app.system.hostname.as_deref().unwrap_or("unknown");
    let hostname = truncate_chars(&sanitize_line(raw_hostname), 24);
    let os_name = sanitize_line(app.system.os);
    let cpu_text = format!("{:.1}%", app.hardware.cpu.usage_percent);
    let swap_text = if app.hardware.swap.total > 0 {
        format!(
            "{}/{}",
            format_bytes(app.hardware.swap.used),
            format_bytes(app.hardware.swap.total)
        )
    } else {
        "off".to_string()
    };
    let procs_text = app.processes.total_count.to_string();

    let mut spans: Vec<Span<'static>> = vec![Span::styled(
        " RUSYS ",
        Style::default()
            .fg(Color::Black)
            .bg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )];
    let mut used = " RUSYS ".chars().count();

    if app.is_editing_layout {
        let badge = " EDIT LAYOUT ";
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            badge,
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ));
        used += 1 + badge.chars().count();
    } else if let Some(panel) = app.expanded_panel {
        let badge = format!(" VIEW: {} ", panel.label());
        used += 1 + badge.chars().count();
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            badge,
            Style::default()
                .fg(Color::Black)
                .bg(Color::Blue)
                .add_modifier(Modifier::BOLD),
        ));
    }

    if app.is_paused {
        let badge = " PAUSED ";
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            badge,
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ));
        used += 1 + badge.chars().count();
    }

    let inner_width = area.width.saturating_sub(2) as usize;
    let segments: [(&str, String, Style); 5] = [
        (
            "Host: ",
            hostname,
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        ("OS: ", os_name, Style::default().fg(Color::Green)),
        (
            "CPU: ",
            cpu_text,
            Style::default()
                .fg(usage_color(app.hardware.cpu.usage_percent as f64 / 100.0))
                .add_modifier(Modifier::BOLD),
        ),
        ("Swap: ", swap_text, Style::default().fg(Color::Magenta)),
        ("Procs: ", procs_text, Style::default().fg(Color::White)),
    ];

    for (idx, (label, value, style)) in segments.into_iter().enumerate() {
        let sep = if idx == 0 { "  " } else { "  |  " };
        let seg_width = sep.chars().count() + label.chars().count() + value.chars().count();
        if used + seg_width > inner_width {
            continue;
        }
        spans.push(Span::raw(sep));
        spans.push(Span::raw(label));
        spans.push(Span::styled(value, style));
        used += seg_width;
    }

    let header = Paragraph::new(Line::from(spans)).block(theme::base_block(app.layout.rounded_borders));
    frame.render_widget(header, area);
}

fn render_system(
    frame: &mut Frame,
    area: Rect,
    sys: &SystemInfo,
    process_count: usize,
    is_edit_selected: bool,
    rounded: bool,
) {
    let block = if is_edit_selected {
        theme::panel_block_with_edit(" System ", false, true, Color::Cyan, rounded)
    } else {
        theme::base_block(rounded)
            .title(" System ")
            .border_style(Style::default().fg(Color::Cyan))
    };
    let inner = block.inner(area);

    let lines = vec![
        kv_line_fit("OS", sys.os, inner.width),
        kv_line_fit("Arch", sys.arch, inner.width),
        kv_line_fit("Family", sys.family, inner.width),
        kv_line_fit(
            "Hostname",
            sys.hostname.as_deref().unwrap_or("unknown"),
            inner.width,
        ),
        kv_line_fit(
            "OS Version",
            sys.os_version.as_deref().unwrap_or("unknown"),
            inner.width,
        ),
        kv_line_fit(
            "Kernel",
            sys.kernel_version.as_deref().unwrap_or("unknown"),
            inner.width,
        ),
        kv_line_fit("Distro", sys.distribution.as_str(), inner.width),
        kv_line_fit("Uptime", format_uptime(sys.uptime), inner.width),
        kv_line_fit("Processes", process_count.to_string(), inner.width),
    ];

    let widget = Paragraph::new(lines).block(block);
    frame.render_widget(widget, area);
}

fn render_hardware(
    frame: &mut Frame,
    area: Rect,
    hw: &HardwareInfo,
    cpu_history: &[u64],
    is_active: bool,
    is_edit_selected: bool,
    rounded: bool,
) {
    let outer = theme::panel_block_with_edit(
        " Hardware ",
        is_active,
        is_edit_selected,
        Color::Magenta,
        rounded,
    );
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let chunks = if inner.height >= 11 {
        Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
        ])
        .split(inner)
    } else {
        let info_height = 2.min(inner.height);
        Layout::vertical([
            Constraint::Length(info_height),
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
            Constraint::Ratio(1, 3),
        ])
        .split(inner)
    };

    let cpu_lines = vec![
        kv_line_fit("CPU", hw.cpu.name.as_str(), inner.width),
        kv_line_fit(
            "Details",
            format!(
                "{} | {} MHz | {} cores",
                sanitize_line(&hw.cpu.manufacturer),
                hw.cpu.frequency,
                hw.cpu.cores
            ),
            inner.width,
        ),
    ];
    frame.render_widget(Paragraph::new(cpu_lines), chunks[0]);

    let cpu_row = Layout::horizontal([Constraint::Percentage(62), Constraint::Percentage(38)])
        .spacing(1)
        .split(chunks[1]);

    let cpu_ratio = (hw.cpu.usage_percent as f64 / 100.0).clamp(0.0, 1.0);
    let mut cpu_gauge = Gauge::default()
        .gauge_style(
            Style::default()
                .fg(usage_color(cpu_ratio))
                .bg(theme::TRACK),
        )
        .ratio(cpu_ratio)
        .label(format!("{:.1}%", hw.cpu.usage_percent));
    if chunks[1].height >= 3 {
        cpu_gauge = cpu_gauge.block(theme::base_block(rounded).title(" CPU Usage "));
    }
    frame.render_widget(cpu_gauge, cpu_row[0]);

    let mut cpu_spark = Sparkline::default()
        .data(cpu_history.iter().copied())
        .max(100)
        .direction(RenderDirection::LeftToRight)
        .style(Style::default().fg(usage_color(cpu_ratio)));
    if chunks[1].height >= 3 {
        cpu_spark = cpu_spark.block(theme::base_block(rounded).title(" CPU 60s "));
    }
    frame.render_widget(cpu_spark, cpu_row[1]);

    let ram_ratio = usage_ratio(hw.ram.used, hw.ram.total);
    let ram_inner_w = if chunks[2].height >= 3 {
        chunks[2].width.saturating_sub(2)
    } else {
        chunks[2].width
    };
    let ram_label = fit_gauge_label(
        format!(
            "{} / {} (Avail: {})",
            format_bytes(hw.ram.used),
            format_bytes(hw.ram.total),
            format_bytes(hw.ram.available)
        ),
        format!(
            "{} / {}",
            format_bytes(hw.ram.used),
            format_bytes(hw.ram.total)
        ),
        ram_ratio,
        ram_inner_w,
    );
    let mut ram_gauge = Gauge::default()
        .gauge_style(
            Style::default()
                .fg(usage_color(ram_ratio))
                .bg(theme::TRACK),
        )
        .ratio(ram_ratio)
        .label(ram_label);
    if chunks[2].height >= 3 {
        ram_gauge = ram_gauge.block(theme::base_block(rounded).title(" RAM Usage "));
    }
    frame.render_widget(ram_gauge, chunks[2]);

    let swap_ratio = usage_ratio(hw.swap.used, hw.swap.total);
    let swap_inner_w = if chunks[3].height >= 3 {
        chunks[3].width.saturating_sub(2)
    } else {
        chunks[3].width
    };
    let swap_label = if hw.swap.total > 0 {
        fit_gauge_label(
            format!(
                "{} / {} (Free: {})",
                format_bytes(hw.swap.used),
                format_bytes(hw.swap.total),
                format_bytes(hw.swap.free)
            ),
            format!(
                "{} / {}",
                format_bytes(hw.swap.used),
                format_bytes(hw.swap.total)
            ),
            swap_ratio,
            swap_inner_w,
        )
    } else if swap_inner_w >= 20 {
        "Not configured (0 B)".to_string()
    } else {
        "off".to_string()
    };
    let mut swap_gauge = Gauge::default()
        .gauge_style(
            Style::default()
                .fg(usage_color(swap_ratio))
                .bg(theme::TRACK),
        )
        .ratio(swap_ratio)
        .label(swap_label);
    if chunks[3].height >= 3 {
        swap_gauge = swap_gauge.block(theme::base_block(rounded).title(" Swap Usage "));
    }
    frame.render_widget(swap_gauge, chunks[3]);
}

fn render_cpu_cores(
    frame: &mut Frame,
    area: Rect,
    hw: &HardwareInfo,
    table_state: &mut TableState,
    is_active: bool,
    is_edit_selected: bool,
    rounded: bool,
) {
    let header = Row::new(["Core", "Freq", "Use", "Load"])
        .style(
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
        .bottom_margin(1);

    let content_width = area.width.saturating_sub(4);
    let compact_cols = content_width < 26;
    let bar_width = if compact_cols {
        4
    } else {
        content_width.saturating_sub(21).clamp(4, 10) as usize
    };

    let rows: Vec<Row> = hw
        .cpu
        .cores_usage
        .iter()
        .map(|core| {
            let ratio = (core.usage_percent as f64 / 100.0).clamp(0.0, 1.0);
            let filled = (ratio * bar_width as f64).round() as usize;
            let empty = bar_width.saturating_sub(filled);
            let freq_text = if compact_cols || core.frequency >= 10_000 {
                format!("{}M", core.frequency)
            } else {
                format!("{}MHz", core.frequency)
            };
            let core_name = sanitize_line(&core.name);
            let color = usage_color(ratio);

            let bar_line = Line::from(vec![
                Span::styled("█".repeat(filled), Style::default().fg(color)),
                Span::styled("░".repeat(empty), theme::muted()),
            ]);

            Row::new(vec![
                Cell::from(core_name),
                Cell::from(freq_text),
                Cell::from(format!("{:.1}%", core.usage_percent)).style(Style::default().fg(color)),
                Cell::from(bar_line),
            ])
        })
        .collect();

    let widths = if compact_cols {
        [
            Constraint::Percentage(26),
            Constraint::Percentage(26),
            Constraint::Percentage(24),
            Constraint::Percentage(24),
        ]
    } else {
        [
            Constraint::Min(5),
            Constraint::Length(7),
            Constraint::Length(6),
            Constraint::Min(bar_width as u16),
        ]
    };

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .block(theme::panel_block_with_edit(
            " CPU Cores ",
            is_active,
            is_edit_selected,
            Color::Green,
            rounded,
        ))
        .row_highlight_style(theme::selection_style(is_active))
        .highlight_symbol(theme::selection_symbol(is_active));

    frame.render_stateful_widget(table, area, table_state);
}

#[allow(clippy::too_many_arguments)]
fn render_processes(
    frame: &mut Frame,
    area: Rect,
    procs: &[&ProcessInfo],
    total_count: usize,
    sort: ProcessSort,
    query: &str,
    is_filtering: bool,
    table_state: &mut TableState,
    is_active: bool,
    is_edit_selected: bool,
    rounded: bool,
) {
    let count_label = if query.is_empty() {
        format!("{}", total_count)
    } else {
        format!("{}/{}", procs.len(), total_count)
    };
    let filter_label = if !query.is_empty() || is_filtering {
        format!(" [Filter: {}]", query)
    } else {
        String::new()
    };
    let title = format!(
        " Processes ({}) [Sort: {}]{} ",
        count_label,
        sort.label(),
        filter_label
    );

    let accent = if is_filtering {
        Color::Yellow
    } else {
        Color::Cyan
    };
    let outer = theme::panel_block_with_edit(
        title,
        is_active || is_filtering,
        is_edit_selected,
        accent,
        rounded,
    );
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let chunks = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).split(inner);

    let inner_w = chunks[0].width;
    let show_split_io = inner_w >= 76;
    let show_combined_io = !show_split_io && inner_w >= 60;

    let header_cells: Vec<&str> = if show_split_io {
        vec!["PID", "Name", "CPU%", "Memory", "R/s", "W/s", "State"]
    } else if show_combined_io {
        vec!["PID", "Name", "CPU%", "Memory", "I/O", "State"]
    } else {
        vec!["PID", "Name", "CPU%", "Memory", "State"]
    };
    let header = Row::new(header_cells)
        .style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .bottom_margin(1);

    let visible_rows = chunks[0].height.saturating_sub(2) as usize;
    let total_rows = procs.len();
    let selected = table_state.selected();
    let mut offset = table_state.offset();
    if total_rows <= visible_rows {
        offset = 0;
    } else {
        if let Some(sel) = selected {
            if sel < offset {
                offset = sel;
            } else if sel >= offset + visible_rows {
                offset = sel + 1 - visible_rows;
            }
        }
        offset = offset.min(total_rows - visible_rows);
    }
    let end = (offset + visible_rows).min(total_rows);

    let rows: Vec<Row> = procs[offset..end]
        .iter()
        .map(|proc_item| {
            let cpu_ratio = (proc_item.cpu_usage as f64 / 100.0).clamp(0.0, 1.0);
            let mut cells = vec![
                Cell::from(proc_item.pid.to_string()),
                Cell::from(proc_item.name.as_str()),
                Cell::from(format!("{:.1}%", proc_item.cpu_usage))
                    .style(Style::default().fg(usage_color(cpu_ratio))),
                Cell::from(format_bytes(proc_item.memory)),
            ];
            if show_split_io {
                cells.push(
                    Cell::from(format_speed(proc_item.io_read_speed))
                        .style(io_read_style(proc_item.io_read_speed > 0.0)),
                );
                cells.push(
                    Cell::from(format_speed(proc_item.io_write_speed))
                        .style(io_write_style(proc_item.io_write_speed > 0.0)),
                );
            } else if show_combined_io {
                let total_speed = proc_item.io_read_speed + proc_item.io_write_speed;
                cells.push(
                    Cell::from(format_speed(total_speed))
                        .style(io_write_style(total_speed > 0.0)),
                );
            }
            cells.push(Cell::from(proc_item.status.as_str()));
            Row::new(cells)
        })
        .collect();

    let widths: Vec<Constraint> = if show_split_io {
        vec![
            Constraint::Length(7),
            Constraint::Min(14),
            Constraint::Length(7),
            Constraint::Length(10),
            Constraint::Length(10),
            Constraint::Length(10),
            Constraint::Length(6),
        ]
    } else if show_combined_io {
        vec![
            Constraint::Length(7),
            Constraint::Min(14),
            Constraint::Length(7),
            Constraint::Length(10),
            Constraint::Length(10),
            Constraint::Length(6),
        ]
    } else {
        vec![
            Constraint::Length(8),
            Constraint::Percentage(36),
            Constraint::Length(8),
            Constraint::Length(11),
            Constraint::Min(8),
        ]
    };

    let table = Table::new(rows, widths)
        .header(header)
        .row_highlight_style(theme::selection_style(is_active))
        .highlight_symbol(theme::selection_symbol(is_active));

    let view_selected = selected
        .filter(|sel| *sel >= offset && *sel < end)
        .map(|sel| sel - offset);
    let mut view_state = TableState::default().with_selected(view_selected);
    frame.render_stateful_widget(table, chunks[0], &mut view_state);
    *table_state.offset_mut() = offset;

    let detail_line = if is_filtering {
        Line::from(vec![
            Span::styled(
                "Filter: ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{}_", query), Style::default().fg(Color::White)),
            Span::styled(
                "  (Enter: apply | Esc: clear)",
                theme::muted(),
            ),
        ])
    } else if let Some(selected) = table_state.selected().and_then(|idx| procs.get(idx)) {
        let gray = Style::default().fg(Color::Gray);
        let spans = vec![
            Span::styled(
                format!("{} (PID {}) | I/O ", selected.name, selected.pid),
                gray,
            ),
            Span::styled(
                format!("R {}", format_speed(selected.io_read_speed)),
                io_read_style(selected.io_read_speed > 0.0),
            ),
            Span::raw(" "),
            Span::styled(
                format!("W {}", format_speed(selected.io_write_speed)),
                io_write_style(selected.io_write_speed > 0.0),
            ),
            Span::styled(
                format!(
                    " (Tot {} / {}) | Virt: {} | {}",
                    format_bytes(selected.io_total_read),
                    format_bytes(selected.io_total_written),
                    format_bytes(selected.virtual_memory),
                    selected.status
                ),
                gray,
            ),
        ];
        truncate_line(spans, chunks[1].width as usize)
    } else if !query.is_empty() {
        Line::from(format!(
            "No processes matching '{}' (Esc to clear filter)",
            query
        ))
        .style(Style::default().fg(Color::Yellow))
    } else {
        Line::from("No process selected").style(Style::default().fg(Color::Gray))
    };

    frame.render_widget(Paragraph::new(detail_line), chunks[1]);
}

fn render_disks(
    frame: &mut Frame,
    area: Rect,
    hw: &HardwareInfo,
    table_state: &mut TableState,
    is_active: bool,
    is_edit_selected: bool,
    rounded: bool,
) {
    let outer = theme::panel_block_with_edit(
        " Storage ",
        is_active,
        is_edit_selected,
        Color::Yellow,
        rounded,
    );
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let chunks = Layout::vertical([Constraint::Min(3), Constraint::Length(1)]).split(inner);
    let inner_w = chunks[0].width as usize;

    enum DiskLayout {
        Wide,
        Medium,
        Compact,
        Tiny,
    }
    let mode = if inner_w >= 74 {
        DiskLayout::Wide
    } else if inner_w >= 52 {
        DiskLayout::Medium
    } else if inner_w >= 30 {
        DiskLayout::Compact
    } else {
        DiskLayout::Tiny
    };

    let (header_cells, widths, mount_w): (Vec<Cell>, Vec<Constraint>, usize) = match mode {
        DiskLayout::Wide => (
            vec![
                Cell::from("Mount"),
                Cell::from("FS"),
                Cell::from(Line::from("Used").right_aligned()),
                Cell::from(Line::from("Free").right_aligned()),
                Cell::from(Line::from("Total").right_aligned()),
                Cell::from(Line::from("Use").right_aligned()),
            ],
            vec![
                Constraint::Min(14),
                Constraint::Length(7),
                Constraint::Length(10),
                Constraint::Length(10),
                Constraint::Length(10),
                Constraint::Length(15),
            ],
            inner_w.saturating_sub(2 + 5 + 52),
        ),
        DiskLayout::Medium => (
            vec![
                Cell::from("Mount"),
                Cell::from("FS"),
                Cell::from(Line::from("Used / Total").right_aligned()),
                Cell::from(Line::from("Free").right_aligned()),
                Cell::from(Line::from("Use").right_aligned()),
            ],
            vec![
                Constraint::Min(12),
                Constraint::Length(6),
                Constraint::Length(13),
                Constraint::Length(6),
                Constraint::Length(6),
            ],
            inner_w.saturating_sub(2 + 4 + 31),
        ),
        DiskLayout::Compact => (
            vec![
                Cell::from("Mount"),
                Cell::from(Line::from("Used/Total").right_aligned()),
                Cell::from(Line::from("Use").right_aligned()),
            ],
            vec![
                Constraint::Min(8),
                Constraint::Length(11),
                Constraint::Length(5),
            ],
            inner_w.saturating_sub(2 + 2 + 16),
        ),
        DiskLayout::Tiny => (
            vec![
                Cell::from("Mount"),
                Cell::from(Line::from("Use").right_aligned()),
            ],
            vec![Constraint::Min(4), Constraint::Length(5)],
            inner_w.saturating_sub(2 + 1 + 5),
        ),
    };

    let header = Row::new(header_cells)
        .style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
        .bottom_margin(1);

    let rows: Vec<Row> = hw
        .disks
        .iter()
        .map(|disk| {
            let raw_mount = if disk.mount_point.is_empty() {
                disk.name.as_str()
            } else {
                disk.mount_point.as_str()
            };
            let mount_label = shorten_mount(raw_mount, mount_w.max(4));
            let fs_label = if disk.file_system.is_empty() {
                "-"
            } else {
                disk.file_system.as_str()
            };
            let ratio = usage_ratio(disk.used, disk.total);
            let pct_color = usage_color(ratio);

            match mode {
                DiskLayout::Wide => {
                    let use_cell = if disk.total == 0 {
                        Cell::from(Line::from("-").right_aligned()).style(theme::muted())
                    } else {
                        const BAR_W: usize = 7;
                        let filled = (ratio.clamp(0.0, 1.0) * BAR_W as f64).round() as usize;
                        let empty = BAR_W.saturating_sub(filled);
                        let mut spans = Vec::with_capacity(3);
                        if filled > 0 {
                            spans.push(Span::styled(
                                "█".repeat(filled),
                                Style::default().fg(pct_color),
                            ));
                        }
                        if empty > 0 {
                            spans.push(Span::styled(
                                "░".repeat(empty),
                                Style::default().fg(theme::TRACK),
                            ));
                        }
                        spans.push(Span::styled(
                            format!(" {:>5.1}%", ratio * 100.0),
                            Style::default().fg(pct_color),
                        ));
                        Cell::from(Line::from(spans).right_aligned())
                    };
                    Row::new(vec![
                        Cell::from(mount_label),
                        Cell::from(truncate_chars(fs_label, 7)).style(theme::muted()),
                        Cell::from(Line::from(format_bytes(disk.used)).right_aligned()),
                        Cell::from(Line::from(format_bytes(disk.available)).right_aligned()),
                        Cell::from(Line::from(format_bytes(disk.total)).right_aligned()),
                        use_cell,
                    ])
                }
                DiskLayout::Medium => {
                    let use_cell = if disk.total == 0 {
                        Cell::from(Line::from("-").right_aligned()).style(theme::muted())
                    } else {
                        Cell::from(Line::from(format!("{:.1}%", ratio * 100.0)).right_aligned())
                            .style(Style::default().fg(pct_color))
                    };
                    Row::new(vec![
                        Cell::from(mount_label),
                        Cell::from(truncate_chars(fs_label, 6)).style(theme::muted()),
                        Cell::from(
                            Line::from(format!(
                                "{} / {}",
                                format_bytes_short(disk.used),
                                format_bytes_short(disk.total)
                            ))
                            .right_aligned(),
                        ),
                        Cell::from(Line::from(format_bytes_short(disk.available)).right_aligned()),
                        use_cell,
                    ])
                }
                DiskLayout::Compact => {
                    let use_cell = if disk.total == 0 {
                        Cell::from(Line::from("-").right_aligned()).style(theme::muted())
                    } else {
                        Cell::from(Line::from(format!("{:.0}%", ratio * 100.0)).right_aligned())
                            .style(Style::default().fg(pct_color))
                    };
                    Row::new(vec![
                        Cell::from(mount_label),
                        Cell::from(
                            Line::from(format!(
                                "{}/{}",
                                format_bytes_short(disk.used),
                                format_bytes_short(disk.total)
                            ))
                            .right_aligned(),
                        ),
                        use_cell,
                    ])
                }
                DiskLayout::Tiny => {
                    let use_cell = if disk.total == 0 {
                        Cell::from(Line::from("-").right_aligned()).style(theme::muted())
                    } else {
                        Cell::from(Line::from(format!("{:.0}%", ratio * 100.0)).right_aligned())
                            .style(Style::default().fg(pct_color))
                    };
                    Row::new(vec![Cell::from(mount_label), use_cell])
                }
            }
        })
        .collect();

    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .row_highlight_style(theme::selection_style(is_active))
        .highlight_symbol(theme::selection_symbol(is_active));

    frame.render_stateful_widget(table, chunks[0], table_state);

    let io_line = if let Some(disk) = table_state
        .selected()
        .and_then(|idx| hw.disks.get(idx))
    {
        let raw_label = if disk.mount_point.is_empty() {
            disk.name.as_str()
        } else {
            disk.mount_point.as_str()
        };
        let label = shorten_mount(raw_label, 14);
        let gray = Style::default().fg(Color::Gray);
        let mut spans = vec![
            Span::styled(format!("I/O [{}]: ", label), gray),
            Span::styled(
                format!("R {}", format_speed(disk.io_read_speed)),
                io_read_style(disk.io_read_speed > 0.0),
            ),
            Span::raw("  "),
            Span::styled(
                format!("W {}", format_speed(disk.io_write_speed)),
                io_write_style(disk.io_write_speed > 0.0),
            ),
        ];
        if chunks[1].width >= 54 {
            spans.push(Span::styled("  |  Total: ", gray));
            spans.push(Span::styled(
                format!("R {}", format_bytes(disk.io_total_read)),
                io_read_style(disk.io_total_read > 0),
            ));
            spans.push(Span::raw("  "));
            spans.push(Span::styled(
                format!("W {}", format_bytes(disk.io_total_written)),
                io_write_style(disk.io_total_written > 0),
            ));
        }
        truncate_line(spans, chunks[1].width as usize)
    } else {
        Line::from("No storage device selected").style(Style::default().fg(Color::Gray))
    };

    frame.render_widget(Paragraph::new(io_line), chunks[1]);
}

fn render_network(
    frame: &mut Frame,
    area: Rect,
    net: &NetworkInfo,
    history: &MetricsHistory,
    table_state: &mut TableState,
    is_active: bool,
    is_edit_selected: bool,
    rounded: bool,
) {
    let outer = theme::panel_block_with_edit(
        " Network ",
        is_active,
        is_edit_selected,
        Color::Blue,
        rounded,
    );
    let inner = outer.inner(area);
    frame.render_widget(outer, area);

    let chunks = Layout::vertical([Constraint::Min(3), Constraint::Length(2)]).split(inner);

    let header = Row::new(["Interface", "Down/s", "Up/s", "RX Total", "TX Total"])
        .style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
        .bottom_margin(1);

    let rows: Vec<Row> = net
        .interfaces
        .iter()
        .map(|iface| {
            Row::new(vec![
                Cell::from(iface.name.as_str()),
                Cell::from(format_speed(iface.download_speed)),
                Cell::from(format_speed(iface.upload_speed)),
                Cell::from(format_bytes(iface.total_received)),
                Cell::from(format_bytes(iface.total_transmitted)),
            ])
        })
        .collect();

    let widths = [
        Constraint::Percentage(22),
        Constraint::Percentage(19),
        Constraint::Percentage(19),
        Constraint::Percentage(20),
        Constraint::Percentage(20),
    ];

    let table = Table::new(rows, widths)
        .header(header)
        .row_highlight_style(theme::selection_style(is_active))
        .highlight_symbol(theme::selection_symbol(is_active));

    frame.render_stateful_widget(table, chunks[0], table_state);

    let selected_iface = table_state
        .selected()
        .and_then(|idx| net.interfaces.get(idx));

    let detail_lines = if let Some(iface) = selected_iface {
        let ips = if iface.ip_addresses.is_empty() {
            "none".to_string()
        } else {
            iface.ip_addresses.join(", ")
        };

        vec![
            sanitize_line(&format!(
                "MAC: {} | MTU: {} | IPs: {}",
                iface.mac_address, iface.mtu, ips
            )),
            sanitize_line(&format!(
                "Pkts: ↓{} ↑{} | Err: ↓{} ↑{} | Delta: ↓{} ↑{}",
                iface.packets_received,
                iface.packets_transmitted,
                iface.errors_received,
                iface.errors_transmitted,
                format_bytes(iface.received),
                format_bytes(iface.transmitted),
            )),
        ]
    } else {
        vec!["No network interface selected".to_string()]
    };

    if inner.width >= 56 {
        let bottom_split = Layout::horizontal([Constraint::Min(28), Constraint::Length(14)])
            .spacing(2)
            .split(chunks[1]);

        let fitted_lines: Vec<Line> = detail_lines
            .into_iter()
            .map(|line| Line::from(truncate_chars(&line, bottom_split[0].width as usize)))
            .collect();

        frame.render_widget(
            Paragraph::new(fitted_lines).style(Style::default().fg(Color::Gray)),
            bottom_split[0],
        );

        let rx_spark_data = selected_iface
            .and_then(|iface| history.net_interfaces.get(&iface.name))
            .map(|(down, _)| down.as_u64_vec())
            .unwrap_or_else(|| history.net_total_down.as_u64_vec());

        let spark_rows =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).split(bottom_split[1]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "RX 60s",
                Style::default().fg(Color::Cyan),
            ))),
            spark_rows[0],
        );
        frame.render_widget(
            Sparkline::default()
                .data(rx_spark_data)
                .direction(RenderDirection::LeftToRight)
                .style(Style::default().fg(Color::Cyan)),
            spark_rows[1],
        );
    } else {
        let fitted_lines: Vec<Line> = detail_lines
            .into_iter()
            .map(|line| Line::from(truncate_chars(&line, chunks[1].width as usize)))
            .collect();
        frame.render_widget(
            Paragraph::new(fitted_lines).style(Style::default().fg(Color::Gray)),
            chunks[1],
        );
    }
}

fn render_expanded_sector(
    frame: &mut Frame,
    area: Rect,
    app: &mut AppData,
    panel: ActivePanel,
) {
    match panel {
        ActivePanel::Hardware => render_expanded_hardware(frame, area, app),
        ActivePanel::CpuCores => render_expanded_cpu_cores(frame, area, app),
        ActivePanel::Processes => render_expanded_processes(frame, area, app),
        ActivePanel::Disks => render_expanded_disks(frame, area, app),
        ActivePanel::Network => render_expanded_network(frame, area, app),
    }
}

fn render_expanded_hardware(frame: &mut Frame, area: Rect, app: &AppData) {
    let chunks = Layout::vertical([
        Constraint::Length(4),
        Constraint::Percentage(48),
        Constraint::Percentage(52),
    ])
    .split(area);

    let ram_pct = usage_ratio(app.hardware.ram.used, app.hardware.ram.total) * 100.0;
    let swap_pct = usage_ratio(app.hardware.swap.used, app.hardware.swap.total) * 100.0;
    let summary = vec![
        Line::from(vec![
            Span::styled("CPU: ", Style::default().fg(Color::Gray).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(
                    "{} ({} MHz, {} cores)  |  Usage: {:.1}%",
                    app.hardware.cpu.name,
                    app.hardware.cpu.frequency,
                    app.hardware.cpu.cores,
                    app.hardware.cpu.usage_percent
                ),
                Style::default().fg(Color::White),
            ),
        ]),
        Line::from(vec![
            Span::styled("Memory: ", Style::default().fg(Color::Gray).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!(
                    "RAM {:.1}% ({} / {})  |  Swap {:.1}% ({} / {})  |  Samples: {}/{}",
                    ram_pct,
                    format_bytes(app.hardware.ram.used),
                    format_bytes(app.hardware.ram.total),
                    swap_pct,
                    format_bytes(app.hardware.swap.used),
                    format_bytes(app.hardware.swap.total),
                    app.history.sample_count(),
                    MAX_HISTORY_SAMPLES
                ),
                Style::default().fg(Color::White),
            ),
        ]),
    ];

    frame.render_widget(
        Paragraph::new(summary).block(
            theme::base_block(app.layout.rounded_borders)
                .title(" Hardware Overview [Expanded] ")
                .border_style(Style::default().fg(Color::Magenta)),
        ),
        chunks[0],
    );

    let x_bounds = [-(MAX_HISTORY_SAMPLES as f64 - 1.0), 0.0];
    let cpu_pts = app.history.cpu_usage.as_chart_points();
    let cpu_datasets = vec![Dataset::default()
        .name(format!("CPU {:.1}%", app.hardware.cpu.usage_percent))
        .marker(symbols::Marker::Braille)
        .graph_type(GraphType::Line)
        .style(Style::default().fg(Color::Green))
        .data(&cpu_pts)];

    let cpu_chart = Chart::new(cpu_datasets)
        .block(
            theme::base_block(app.layout.rounded_borders)
                .title(" Global CPU Usage (60 Samples) ")
                .border_style(Style::default().fg(Color::Green)),
        )
        .x_axis(time_x_axis(x_bounds))
        .y_axis(percent_y_axis())
        .legend_position(Some(LegendPosition::TopRight));
    frame.render_widget(cpu_chart, chunks[1]);

    let ram_pts = app.history.ram_usage_pct.as_chart_points();
    let swap_pts = app.history.swap_usage_pct.as_chart_points();
    let mem_datasets = vec![
        Dataset::default()
            .name(format!("RAM {:.1}%", ram_pct))
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Cyan))
            .data(&ram_pts),
        Dataset::default()
            .name(format!("Swap {:.1}%", swap_pct))
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Magenta))
            .data(&swap_pts),
    ];

    let mem_chart = Chart::new(mem_datasets)
        .block(
            theme::base_block(app.layout.rounded_borders)
                .title(" RAM & Swap Usage History (60 Samples) ")
                .border_style(Style::default().fg(Color::Magenta)),
        )
        .x_axis(time_x_axis(x_bounds))
        .y_axis(percent_y_axis())
        .legend_position(Some(LegendPosition::TopRight));
    frame.render_widget(mem_chart, chunks[2]);
}

fn render_expanded_cpu_cores(frame: &mut Frame, area: Rect, app: &mut AppData) {
    let chunks = Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(area);

    let bars: Vec<Bar> = app
        .hardware
        .cpu
        .cores_usage
        .iter()
        .enumerate()
        .map(|(idx, core)| {
            let ratio = (core.usage_percent as f64 / 100.0).clamp(0.0, 1.0);
            let is_selected = app.cpu_table_state.selected() == Some(idx);
            let bar_color = if is_selected {
                Color::Cyan
            } else {
                usage_color(ratio)
            };
            Bar::with_label(core.name.clone(), core.usage_percent.round() as u64)
                .text_value(format!("{:.0}%", core.usage_percent))
                .style(Style::default().fg(bar_color))
        })
        .collect();

    let bar_chart = BarChart::new(bars)
        .block(
            theme::base_block(app.layout.rounded_borders)
                .title(format!(
                    " CPU Cores Load ({} cores | Global: {:.1}%) [Expanded] ",
                    app.hardware.cpu.cores, app.hardware.cpu.usage_percent
                ))
                .border_style(Style::default().fg(Color::Green)),
        )
        .bar_width(5)
        .bar_gap(2)
        .max(100)
        .label_style(Style::default().fg(Color::White))
        .value_style(Style::default().fg(Color::White).add_modifier(Modifier::BOLD));
    frame.render_widget(bar_chart, chunks[0]);

    let bottom = Layout::horizontal([Constraint::Percentage(42), Constraint::Percentage(58)])
        .split(chunks[1]);

    render_cpu_cores(
        frame,
        bottom[0],
        &app.hardware,
        &mut app.cpu_table_state,
        true,
        false,
        app.layout.rounded_borders,
    );

    let selected_idx = app.cpu_table_state.selected().unwrap_or(0);
    let selected_core_name = app
        .hardware
        .cpu
        .cores_usage
        .get(selected_idx)
        .map(|c| c.name.as_str())
        .unwrap_or("Core");
    let selected_core_val = app
        .hardware
        .cpu
        .cores_usage
        .get(selected_idx)
        .map(|c| c.usage_percent)
        .unwrap_or(0.0);

    let x_bounds = [-(MAX_HISTORY_SAMPLES as f64 - 1.0), 0.0];
    let global_pts = app.history.cpu_usage.as_chart_points();
    let core_pts = app
        .history
        .per_core
        .get(selected_idx)
        .map(|s| s.as_chart_points())
        .unwrap_or_default();

    let datasets = vec![
        Dataset::default()
            .name(format!("Global {:.1}%", app.hardware.cpu.usage_percent))
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Green))
            .data(&global_pts),
        Dataset::default()
            .name(format!("{} {:.1}%", selected_core_name, selected_core_val))
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Cyan))
            .data(&core_pts),
    ];

    let core_chart = Chart::new(datasets)
        .block(
            theme::base_block(app.layout.rounded_borders)
                .title(format!(
                    " {} vs Global CPU (60 Samples) ",
                    selected_core_name
                ))
                .border_style(Style::default().fg(Color::Cyan)),
        )
        .x_axis(time_x_axis(x_bounds))
        .y_axis(percent_y_axis())
        .legend_position(Some(LegendPosition::TopRight));
    frame.render_widget(core_chart, bottom[1]);
}

fn render_expanded_processes(frame: &mut Frame, area: Rect, app: &mut AppData) {
    let chunks = Layout::vertical([Constraint::Percentage(48), Constraint::Percentage(52)])
        .split(area);
    let top_cols = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
        .split(chunks[0]);

    let filtered_procs = filter_process(&app.processes.processes, &app.process_query);

    let selected_proc = app
        .process_table_state
        .selected()
        .and_then(|idx| filtered_procs.get(idx).copied());
    let selected_pid = selected_proc.map(|p| p.pid);

    let top_bars: Vec<HorizontalBarItem> = filtered_procs
        .iter()
        .take(12)
        .map(|proc_info| {
            let ratio = (proc_info.cpu_usage as f64 / 100.0).clamp(0.0, 1.0);
            let is_selected = selected_pid == Some(proc_info.pid);
            let color = if is_selected {
                Color::Cyan
            } else {
                usage_color(ratio)
            };
            HorizontalBarItem {
                label: format!("{} ({})", proc_info.name, proc_info.pid),
                value_text: format!("{:.1}%", proc_info.cpu_usage),
                ratio,
                color,
                is_selected,
            }
        })
        .collect();

    let bars_title = format!(
        " Top Processes CPU% (Sort: {}) [Expanded] ",
        app.process_sort.label()
    );
    render_horizontal_bars(
        frame,
        top_cols[0],
        &bars_title,
        Color::Cyan,
        app.layout.rounded_borders,
        &top_bars,
        "No matching processes",
    );

    let x_bounds = [-(MAX_HISTORY_SAMPLES as f64 - 1.0), 0.0];
    let proc_entry = selected_proc.and_then(|p| {
        app.history
            .processes
            .get(&p.pid)
            .filter(|entry| entry.start_time == p.start_time && &*entry.name == p.name.as_str())
    });
    let proc_cpu_pts = proc_entry
        .map(|entry| entry.cpu.as_chart_points())
        .unwrap_or_default();
    let max_proc_cpu = proc_entry
        .map(|entry| entry.cpu.max_value())
        .unwrap_or(0.0)
        .max(10.0)
        .ceil();

    let proc_mem_spark = proc_entry
        .map(|entry| entry.mem_mb.as_u64_vec())
        .unwrap_or_default();
    let proc_mem_peak_mb = proc_entry
        .map(|entry| entry.mem_mb.max_value())
        .unwrap_or(0.0);

    let proc_title = match selected_proc {
        Some(p) => format!(
            " {} (PID {}) CPU History (60 Samples) ",
            p.name, p.pid
        ),
        None => " Selected Process CPU History (60 Samples) ".to_string(),
    };
    let proc_label = selected_proc
        .map(|p| format!("CPU {:.1}%", p.cpu_usage))
        .unwrap_or_else(|| "CPU %".to_string());

    let right_split =
        Layout::vertical([Constraint::Min(6), Constraint::Length(4)]).split(top_cols[1]);

    let datasets = vec![Dataset::default()
        .name(proc_label)
        .marker(symbols::Marker::Braille)
        .graph_type(GraphType::Line)
        .style(Style::default().fg(Color::Yellow))
        .data(&proc_cpu_pts)];

    let y_mid = format!("{:.0}%", max_proc_cpu / 2.0);
    let y_top = format!("{:.0}%", max_proc_cpu);
    let proc_chart = Chart::new(datasets)
        .block(
            theme::base_block(app.layout.rounded_borders)
                .title(proc_title)
                .border_style(Style::default().fg(Color::Yellow)),
        )
        .x_axis(time_x_axis(x_bounds))
        .y_axis(
            Axis::default()
                .title("CPU%")
                .style(Style::default().fg(Color::Gray))
                .bounds([0.0, max_proc_cpu])
                .labels(["0%".to_string(), y_mid, y_top]),
        )
        .legend_position(Some(LegendPosition::TopRight));
    frame.render_widget(proc_chart, right_split[0]);

    let mem_title = match selected_proc {
        Some(p) => Line::from(vec![
            Span::raw(format!(
                " RAM: {} (Peak: {:.1} MB) | I/O ",
                format_bytes(p.memory),
                proc_mem_peak_mb,
            )),
            Span::styled(
                format!("R {}", format_speed(p.io_read_speed)),
                io_read_style(p.io_read_speed > 0.0),
            ),
            Span::raw(" / "),
            Span::styled(
                format!("W {} ", format_speed(p.io_write_speed)),
                io_write_style(p.io_write_speed > 0.0),
            ),
        ]),
        None => Line::from(" RAM History (60 Samples) "),
    };
    let mem_spark = Sparkline::default()
        .block(
            theme::base_block(app.layout.rounded_borders)
                .title(mem_title)
                .border_style(Style::default().fg(Color::Magenta)),
        )
        .data(proc_mem_spark)
        .direction(RenderDirection::LeftToRight)
        .style(Style::default().fg(Color::Magenta));
    frame.render_widget(mem_spark, right_split[1]);

    render_processes(
        frame,
        chunks[1],
        &filtered_procs,
        app.processes.total_count,
        app.process_sort,
        &app.process_query,
        app.is_filtering_processes,
        &mut app.process_table_state,
        true,
        false,
        app.layout.rounded_borders,
    );
}

fn render_expanded_disks(frame: &mut Frame, area: Rect, app: &mut AppData) {
    let chunks = Layout::vertical([Constraint::Percentage(54), Constraint::Percentage(46)])
        .split(area);

    let disk_bars: Vec<HorizontalBarItem> = app
        .hardware
        .disks
        .iter()
        .enumerate()
        .map(|(idx, disk)| {
            let raw_label = if disk.mount_point.is_empty() {
                disk.name.as_str()
            } else {
                disk.mount_point.as_str()
            };
            let ratio = usage_ratio(disk.used, disk.total);
            let is_selected = app.disk_table_state.selected() == Some(idx);
            let color = if is_selected {
                Color::Cyan
            } else {
                usage_color(ratio)
            };
            HorizontalBarItem {
                label: raw_label.to_string(),
                value_text: format!("{:.0}%", ratio * 100.0),
                ratio,
                color,
                is_selected,
            }
        })
        .collect();

    render_horizontal_bars(
        frame,
        chunks[0],
        " Storage Usage by Volume (%) [Expanded] ",
        Color::Yellow,
        app.layout.rounded_borders,
        &disk_bars,
        "No storage devices detected",
    );

    let bottom = Layout::horizontal([Constraint::Percentage(62), Constraint::Percentage(38)])
        .split(chunks[1]);

    render_disks(
        frame,
        bottom[0],
        &app.hardware,
        &mut app.disk_table_state,
        true,
        false,
        app.layout.rounded_borders,
    );

    let detail_block = theme::base_block(app.layout.rounded_borders)
        .title(" Selected Volume ")
        .border_style(Style::default().fg(Color::Yellow));
    let inner = detail_block.inner(bottom[1]);
    frame.render_widget(detail_block, bottom[1]);

    if let Some(disk) = app
        .disk_table_state
        .selected()
        .and_then(|idx| app.hardware.disks.get(idx))
    {
        let ratio = usage_ratio(disk.used, disk.total);
        let parts = Layout::vertical([Constraint::Min(5), Constraint::Length(3)]).split(inner);
        let lines = vec![
            kv_line_fit("Device", disk.name.as_str(), inner.width),
            kv_line_fit("Mount", disk.mount_point.as_str(), inner.width),
            kv_line_fit("FS", disk.file_system.as_str(), inner.width),
            kv_line_fit("Used", format_bytes(disk.used), inner.width),
            kv_line_fit("Available", format_bytes(disk.available), inner.width),
            kv_line_fit("Total", format_bytes(disk.total), inner.width),
            io_kv_line(
                "I/O Rate",
                format_speed(disk.io_read_speed),
                disk.io_read_speed > 0.0,
                format_speed(disk.io_write_speed),
                disk.io_write_speed > 0.0,
                inner.width,
            ),
            io_kv_line(
                "I/O Total",
                format_bytes(disk.io_total_read),
                disk.io_total_read > 0,
                format_bytes(disk.io_total_written),
                disk.io_total_written > 0,
                inner.width,
            ),
        ];
        frame.render_widget(Paragraph::new(lines), parts[0]);
        let gauge = Gauge::default()
            .block(theme::base_block(app.layout.rounded_borders).title(" Capacity "))
            .gauge_style(
                Style::default()
                    .fg(usage_color(ratio))
                    .bg(theme::TRACK),
            )
            .ratio(ratio)
            .label(format!("{:.1}% used", ratio * 100.0));
        frame.render_widget(gauge, parts[1]);
    } else {
        frame.render_widget(Paragraph::new("No storage device selected"), inner);
    }
}

fn render_expanded_network(frame: &mut Frame, area: Rect, app: &mut AppData) {
    let chunks = Layout::vertical([Constraint::Percentage(56), Constraint::Percentage(44)])
        .split(area);

    let selected_iface = app
        .network_table_state
        .selected()
        .and_then(|idx| app.network.interfaces.get(idx));

    let (down_pts, up_pts, chart_title, down_now, up_now) = if let Some(iface) = selected_iface {
        let (d, u) = app
            .history
            .net_interfaces
            .get(&iface.name)
            .map(|(down, up)| (down.as_chart_points(), up.as_chart_points()))
            .unwrap_or_default();
        (
            d,
            u,
            format!(" Network Throughput — {} (60 Samples) [Expanded] ", iface.name),
            iface.download_speed,
            iface.upload_speed,
        )
    } else {
        (
            app.history.net_total_down.as_chart_points(),
            app.history.net_total_up.as_chart_points(),
            " Network Throughput — All Interfaces (60 Samples) [Expanded] ".to_string(),
            app.history.net_total_down.latest().unwrap_or(0.0),
            app.history.net_total_up.latest().unwrap_or(0.0),
        )
    };

    let max_speed = down_pts
        .iter()
        .chain(up_pts.iter())
        .map(|(_, y)| *y)
        .fold(0.0_f64, f64::max);
    let y_max = (max_speed.max(1024.0) * 1.15).ceil();

    let x_bounds = [-(MAX_HISTORY_SAMPLES as f64 - 1.0), 0.0];
    let datasets = vec![
        Dataset::default()
            .name(format!("Down {}", format_speed(down_now)))
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Cyan))
            .data(&down_pts),
        Dataset::default()
            .name(format!("Up {}", format_speed(up_now)))
            .marker(symbols::Marker::Braille)
            .graph_type(GraphType::Line)
            .style(Style::default().fg(Color::Magenta))
            .data(&up_pts),
    ];

    let net_chart = Chart::new(datasets)
        .block(
            theme::base_block(app.layout.rounded_borders)
                .title(chart_title)
                .border_style(Style::default().fg(Color::Blue)),
        )
        .x_axis(time_x_axis(x_bounds))
        .y_axis(
            Axis::default()
                .title("Speed")
                .style(Style::default().fg(Color::Gray))
                .bounds([0.0, y_max])
                .labels([
                    format_speed(0.0),
                    format_speed(y_max / 2.0),
                    format_speed(y_max),
                ]),
        )
        .legend_position(Some(LegendPosition::TopRight));
    frame.render_widget(net_chart, chunks[0]);

    render_network(
        frame,
        chunks[1],
        &app.network,
        &app.history,
        &mut app.network_table_state,
        true,
        false,
        app.layout.rounded_borders,
    );
}

fn time_x_axis<'a>(bounds: [f64; 2]) -> Axis<'a> {
    Axis::default()
        .title("Time")
        .style(Style::default().fg(Color::Gray))
        .bounds(bounds)
        .labels(["-59s", "-30s", "now"])
}

fn percent_y_axis<'a>() -> Axis<'a> {
    Axis::default()
        .title("%")
        .style(Style::default().fg(Color::Gray))
        .bounds([0.0, 100.0])
        .labels(["0%", "50%", "100%"])
}

fn render_footer(frame: &mut Frame, area: Rect, app: &AppData) {
    let spans = if app.is_filtering_processes {
        vec![
            Span::styled(
                " [Type] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Filter by Name  "),
            Span::styled(
                "[Backspace] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Delete  "),
            Span::styled(
                "[Enter] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Apply  "),
            Span::styled(
                "[Esc] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Clear"),
        ]
    } else if app.is_editing_layout {
        vec![
            Span::styled(
                " [1-6/Tab] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Panel  "),
            Span::styled(
                "[Space/v] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Toggle  "),
            Span::styled(
                "[←↑↓→] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Move  "),
            Span::styled(
                "[b] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Borders  "),
            Span::styled(
                "[0] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Reset  "),
            Span::styled(
                "[e/Esc] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Done"),
        ]
    } else {
        let esc_label = if app.expanded_panel.is_some() {
            "Back  "
        } else if !app.process_query.is_empty() {
            "Clear  "
        } else {
            "Quit  "
        };
        let enter_label = if app.expanded_panel.is_some() {
            "Close  "
        } else {
            "Graph  "
        };
        let space_label = if app.is_paused {
            "Resume  "
        } else {
            "Pause  "
        };

        vec![
            Span::styled(
                " [q/Esc] ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(esc_label),
            Span::styled(
                "[Enter] ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(enter_label),
            Span::styled(
                "[Space] ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(space_label),
            Span::styled(
                "[r] ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Refresh  "),
            Span::styled(
                "[/] ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Filter  "),
            Span::styled(
                "[s] ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Sort  "),
            Span::styled(
                "[Tab] ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Panel  "),
            Span::styled(
                "[e] ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Edit  "),
            Span::styled(
                "[↑/↓] ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Select"),
        ]
    };

    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn sanitize_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch.is_control() || ch == ' ' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars <= 3 {
        return text.chars().take(max_chars).collect();
    }
    let mut out: String = text.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

fn fit_gauge_label(full: String, short: String, ratio: f64, width: u16) -> String {
    let avail = width as usize;
    if full.chars().count() <= avail {
        full
    } else if short.chars().count() <= avail {
        short
    } else {
        format!("{:.0}%", ratio * 100.0)
    }
}

fn kv_line_fit(key: &str, value: impl Into<String>, max_width: u16) -> Line<'static> {
    let clean = sanitize_line(&value.into());
    let width = max_width as usize;
    if width <= 16 {
        let short = truncate_chars(&format!("{}: {}", key, clean), width);
        return Line::from(Span::styled(short, Style::default().fg(Color::White)));
    }
    let prefix = format!("{:<11}: ", key);
    let prefix_len = prefix.chars().count();
    let fitted = truncate_chars(&clean, width.saturating_sub(prefix_len));
    Line::from(vec![
        Span::styled(
            prefix,
            Style::default()
                .fg(Color::Gray)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(fitted, Style::default().fg(Color::White)),
    ])
}

fn io_read_style(active: bool) -> Style {
    if active {
        Style::default().fg(Color::Green)
    } else {
        theme::muted()
    }
}

fn io_write_style(active: bool) -> Style {
    if active {
        Style::default().fg(Color::Yellow)
    } else {
        theme::muted()
    }
}

fn truncate_line(spans: Vec<Span<'static>>, max_chars: usize) -> Line<'static> {
    if max_chars == 0 {
        return Line::from("");
    }
    let total: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    if total <= max_chars {
        return Line::from(spans);
    }
    if max_chars <= 3 {
        let mut out = String::new();
        let mut rem = max_chars;
        for span in spans {
            if rem == 0 {
                break;
            }
            let take: String = span.content.chars().take(rem).collect();
            rem -= take.chars().count();
            out.push_str(&take);
        }
        return Line::from(Span::styled(out, Style::default().fg(Color::Gray)));
    }
    let mut remaining = max_chars - 3;
    let mut out = Vec::new();
    for span in spans {
        if remaining == 0 {
            break;
        }
        let len = span.content.chars().count();
        if len <= remaining {
            remaining -= len;
            out.push(span);
        } else {
            let cut: String = span.content.chars().take(remaining).collect();
            out.push(Span::styled(cut, span.style));
            remaining = 0;
        }
    }
    out.push(Span::styled("...", Style::default().fg(Color::Gray)));
    Line::from(out)
}

fn io_kv_line(
    key: &str,
    read_val: String,
    read_active: bool,
    write_val: String,
    write_active: bool,
    max_width: u16,
) -> Line<'static> {
    let prefix = format!("{:<11}: ", key);
    let spans = vec![
        Span::styled(
            prefix,
            Style::default()
                .fg(Color::Gray)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("R {}", read_val), io_read_style(read_active)),
        Span::raw("  "),
        Span::styled(format!("W {}", write_val), io_write_style(write_active)),
    ];
    truncate_line(spans, max_width as usize)
}

struct HorizontalBarItem {
    label: String,
    value_text: String,
    ratio: f64,
    color: Color,
    is_selected: bool,
}

fn render_horizontal_bars(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    border_color: Color,
    rounded: bool,
    items: &[HorizontalBarItem],
    empty_text: &str,
) {
    let block = theme::base_block(rounded)
        .title(title.to_string())
        .border_style(Style::default().fg(border_color));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if inner.width == 0 || inner.height == 0 {
        return;
    }
    if items.is_empty() {
        frame.render_widget(
            Paragraph::new(empty_text.to_string()).style(theme::muted()),
            inner,
        );
        return;
    }

    let max_h = inner.height as usize;
    let use_gaps = items.len() > 1 && max_h >= items.len().saturating_mul(2).saturating_sub(1);
    let visible_count = if use_gaps {
        ((max_h + 1) / 2).min(items.len())
    } else {
        max_h.min(items.len())
    };
    let visible = &items[..visible_count];

    let max_label_cap = ((inner.width as usize) / 3).clamp(8, 22);
    let label_w = visible
        .iter()
        .map(|it| it.label.chars().count())
        .max()
        .unwrap_or(1)
        .min(max_label_cap);
    let val_w = visible
        .iter()
        .map(|it| it.value_text.chars().count())
        .max()
        .unwrap_or(4);

    let chrome = 1 + label_w + 2 + 2 + val_w + 1;
    let bar_w = (inner.width as usize).saturating_sub(chrome);

    let total_rows = if use_gaps {
        visible.len().saturating_mul(2).saturating_sub(1)
    } else {
        visible.len()
    };
    let top_pad = max_h.saturating_sub(total_rows) / 2;

    let mut lines: Vec<Line<'static>> = Vec::with_capacity(max_h);
    for _ in 0..top_pad {
        lines.push(Line::from(""));
    }

    for (idx, item) in visible.iter().enumerate() {
        let lbl_fitted = truncate_chars(&item.label, label_w);
        let lbl_padded = format!("{:<width$}", lbl_fitted, width = label_w);
        let val_padded = format!("{:>width$}", item.value_text, width = val_w);

        let label_style = if item.is_selected {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White)
        };
        let value_style = if item.is_selected {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD)
        };

        let mut spans = vec![
            Span::raw(" "),
            Span::styled(lbl_padded, label_style),
            Span::raw("  "),
        ];

        if bar_w >= 4 {
            let clamped = item.ratio.clamp(0.0, 1.0);
            let filled = (clamped * bar_w as f64).round() as usize;
            let empty = bar_w.saturating_sub(filled);
            if filled > 0 {
                spans.push(Span::styled(
                    "█".repeat(filled),
                    Style::default().fg(item.color),
                ));
            }
            if empty > 0 {
                spans.push(Span::styled(
                    "░".repeat(empty),
                    Style::default().fg(theme::TRACK),
                ));
            }
            spans.push(Span::raw("  "));
        }

        spans.push(Span::styled(val_padded, value_style));
        lines.push(Line::from(spans));

        if use_gaps && idx + 1 < visible.len() {
            lines.push(Line::from(""));
        }
    }

    frame.render_widget(Paragraph::new(lines), inner);
}

fn usage_ratio(used: u64, total: u64) -> f64 {
    if total > 0 {
        (used as f64 / total as f64).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
fn usage_bar(ratio: f64, width: usize) -> String {
    let clamped = ratio.clamp(0.0, 1.0);
    let filled = (clamped * width as f64).round() as usize;
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

fn usage_color(ratio: f64) -> Color {
    if ratio >= 0.85 {
        Color::Red
    } else if ratio >= 0.65 {
        Color::Yellow
    } else {
        Color::Green
    }
}

fn shorten_mount(path: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if path.chars().count() <= max_chars {
        return path.to_string();
    }
    if let Some((_, last)) = path.rsplit_once('/') {
        if !last.is_empty() && max_chars >= 5 {
            let prefix = "…/";
            let avail = max_chars.saturating_sub(prefix.chars().count());
            let tail = if last.chars().count() <= avail {
                last.to_string()
            } else {
                truncate_chars(last, avail)
            };
            return format!("{}{}", prefix, tail);
        }
    }
    truncate_chars(path, max_chars)
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;

    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.2} KB", b / KB)
    } else {
        format!("{} B", bytes)
    }
}

fn format_bytes_short(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;

    if b >= TB {
        let v = b / TB;
        if v >= 10.0 {
            format!("{:.0}T", v)
        } else {
            format!("{:.1}T", v)
        }
    } else if b >= GB {
        let v = b / GB;
        if v >= 10.0 {
            format!("{:.0}G", v)
        } else {
            format!("{:.1}G", v)
        }
    } else if b >= MB {
        let v = b / MB;
        if v >= 10.0 {
            format!("{:.0}M", v)
        } else {
            format!("{:.1}M", v)
        }
    } else if b >= KB {
        let v = b / KB;
        if v >= 10.0 {
            format!("{:.0}K", v)
        } else {
            format!("{:.1}K", v)
        }
    } else {
        format!("{}B", bytes)
    }
}

fn format_speed(bytes_per_sec: f64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;

    if bytes_per_sec >= GB {
        format!("{:.2} GB/s", bytes_per_sec / GB)
    } else if bytes_per_sec >= MB {
        format!("{:.2} MB/s", bytes_per_sec / MB)
    } else if bytes_per_sec >= KB {
        format!("{:.1} KB/s", bytes_per_sec / KB)
    } else {
        format!("{:.0} B/s", bytes_per_sec)
    }
}

fn format_uptime(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    let secs = seconds % 60;

    if days > 0 {
        format!("{}d {}h {}m {}s", days, hours, minutes, secs)
    } else if hours > 0 {
        format!("{}h {}m {}s", hours, minutes, secs)
    } else if minutes > 0 {
        format!("{}m {}s", minutes, secs)
    } else {
        format!("{}s", secs)
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{backend::TestBackend, style::Color, text::Span, widgets::TableState, Terminal};

    use crate::config::{DashboardLayout, MoveDir, PanelId};

    use super::{
        draw, format_bytes, format_speed, format_uptime, render_processes, usage_bar, usage_ratio,
        ActivePanel, AppData, ProcessInfo, ProcessSort,
    };

    fn test_app() -> AppData {
        AppData::with_layout(
            DashboardLayout::default(),
            None,
            "Test default".to_string(),
        )
    }

    #[test]
    fn process_table_renders_only_the_visible_window() {
        let procs: Vec<ProcessInfo> = (0..200u32)
            .map(|i| ProcessInfo {
                pid: 1000 + i,
                start_time: 1,
                name: format!("proc{}", i),
                cpu_usage: 0.0,
                memory: 1024,
                virtual_memory: 2048,
                io_read_speed: 0.0,
                io_write_speed: 0.0,
                io_total_read: 0,
                io_total_written: 0,
                status: "Run".to_string(),
            })
            .collect();
        let refs: Vec<&ProcessInfo> = procs.iter().collect();

        let mut state = TableState::default();
        state.select(Some(150));

        let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
        terminal
            .draw(|frame| {
                render_processes(
                    frame,
                    frame.area(),
                    &refs,
                    200,
                    ProcessSort::Pid,
                    "",
                    false,
                    &mut state,
                    true,
                    false,
                    true,
                );
            })
            .unwrap();

        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();

        assert!(text.contains("1150"));
        assert!(!text.contains("1010"));
        assert!(state.offset() > 0);
        assert_eq!(state.selected(), Some(150));
    }

    #[test]
    fn active_panel_is_marked_in_the_title() {
        let procs: Vec<ProcessInfo> = (0..3u32)
            .map(|i| ProcessInfo {
                pid: 1 + i,
                start_time: 1,
                name: format!("proc{}", i),
                cpu_usage: 0.0,
                memory: 1024,
                virtual_memory: 2048,
                io_read_speed: 0.0,
                io_write_speed: 0.0,
                io_total_read: 0,
                io_total_written: 0,
                status: "Run".to_string(),
            })
            .collect();
        let refs: Vec<&ProcessInfo> = procs.iter().collect();

        let render = |is_active: bool| -> String {
            let mut state = TableState::default();
            let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
            terminal
                .draw(|frame| {
                    render_processes(
                        frame,
                        frame.area(),
                        &refs,
                        3,
                        ProcessSort::Pid,
                        "",
                        false,
                        &mut state,
                        is_active,
                        false,
                        true,
                    );
                })
                .unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect()
        };

        assert!(render(true).contains("▶ Processes"));
        assert!(!render(false).contains('▶'));
    }

    #[test]
    fn formats_bytes_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1024), "1.00 KB");
        assert_eq!(format_bytes(1024 * 1024), "1.00 MB");
        assert_eq!(format_bytes(1024 * 1024 * 1024), "1.00 GB");
    }

    #[test]
    fn formats_speed_units() {
        assert_eq!(format_speed(500.0), "500 B/s");
        assert_eq!(format_speed(2048.0), "2.0 KB/s");
        assert_eq!(format_speed(1024.0 * 1024.0), "1.00 MB/s");
        assert_eq!(format_speed(1024.0 * 1024.0 * 1024.0), "1.00 GB/s");
    }

    #[test]
    fn formats_uptime_durations() {
        assert_eq!(format_uptime(45), "45s");
        assert_eq!(format_uptime(125), "2m 5s");
        assert_eq!(format_uptime(3_661), "1h 1m 1s");
        assert_eq!(format_uptime(90_061), "1d 1h 1m 1s");
    }

    #[test]
    fn computes_usage_ratio_and_bar_safely() {
        assert_eq!(usage_ratio(0, 0), 0.0);
        assert_eq!(usage_ratio(50, 100), 0.5);
        assert_eq!(usage_ratio(150, 100), 1.0);
        assert_eq!(usage_bar(0.0, 4), "░░░░");
        assert_eq!(usage_bar(0.5, 4), "██░░");
        assert_eq!(usage_bar(1.0, 4), "████");
    }

    #[test]
    fn debounces_consecutive_manual_refreshes() {
        let mut app = test_app();
        assert_eq!(app.history.sample_count(), 1);

        // Consecutive manual refresh immediately after startup is debounced
        assert!(!app.refresh_manual());
        assert_eq!(app.history.sample_count(), 1);

        // After MINIMUM_CPU_UPDATE_INTERVAL, manual refresh succeeds and records 1 valid sample
        std::thread::sleep(
            sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + std::time::Duration::from_millis(30),
        );
        assert!(app.refresh_manual());
        assert_eq!(app.history.sample_count(), 2);

        // Immediate second manual refresh right after is blocked
        assert!(!app.refresh_manual());
        assert_eq!(app.history.sample_count(), 2);
    }

    #[test]
    fn pause_freezes_tick_updates_and_resume_resets_baselines() {
        let mut app = test_app();
        assert!(!app.is_paused);
        assert_eq!(app.history.sample_count(), 1);

        app.toggle_pause();
        assert!(app.is_paused);

        std::thread::sleep(
            sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + std::time::Duration::from_millis(30),
        );

        // Tick does nothing while paused
        app.refresh_tick();
        assert_eq!(app.history.sample_count(), 1);

        // Manual refresh while paused updates non-rate state without adding history samples
        assert!(app.refresh_manual());
        assert_eq!(app.history.sample_count(), 1);

        // Resuming re-baselines collectors without recording a spike sample
        app.toggle_pause();
        assert!(!app.is_paused);
        assert_eq!(app.history.sample_count(), 1);

        // Next tick after minimum interval records clean post-resume sample
        std::thread::sleep(
            sysinfo::MINIMUM_CPU_UPDATE_INTERVAL + std::time::Duration::from_millis(30),
        );
        app.refresh_tick();
        assert_eq!(app.history.sample_count(), 2);
    }

    #[test]
    fn cycles_panels_and_toggles_expanded_view() {
        let mut app = test_app();
        assert_eq!(app.active_panel, ActivePanel::Processes);
        assert_eq!(app.expanded_panel, None);

        app.toggle_expanded();
        assert_eq!(app.expanded_panel, Some(ActivePanel::Processes));

        app.toggle_panel();
        assert_eq!(app.active_panel, ActivePanel::CpuCores);
        assert_eq!(app.expanded_panel, Some(ActivePanel::CpuCores));

        app.toggle_panel();
        assert_eq!(app.active_panel, ActivePanel::Disks);
        app.toggle_panel();
        assert_eq!(app.active_panel, ActivePanel::Network);
        app.toggle_panel();
        assert_eq!(app.active_panel, ActivePanel::Hardware);
        app.toggle_panel();
        assert_eq!(app.active_panel, ActivePanel::Processes);

        app.close_expanded();
        assert_eq!(app.expanded_panel, None);
    }

    #[test]
    fn tab_skips_hidden_panels_in_normal_mode() {
        let mut app = test_app();
        app.toggle_edit_mode();
        app.edit_select_number(PanelId::CpuCores.number());
        app.edit_toggle_visibility();
        app.exit_edit_mode();

        assert_eq!(app.active_panel, ActivePanel::Processes);
        app.toggle_panel();
        assert_eq!(app.active_panel, ActivePanel::Disks);
    }

    #[test]
    fn edit_mode_renders_dock_and_reflows_hidden_panels() {
        let mut app = test_app();
        app.config_path_display = "~/.config/rusys/layout.toml".to_string();
        app.toggle_edit_mode();
        app.edit_select_number(PanelId::CpuCores.number());
        app.edit_toggle_visibility();
        app.edit_toggle_borders();
        app.edit_select_number(PanelId::Processes.number());
        app.edit_move(MoveDir::Right);

        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();

        assert!(text.contains("EDIT LAYOUT"));
        assert!(text.contains("Edit: Panels"));
        assert!(text.contains("Style"));
        assert!(text.contains("Square"));
        assert!(text.contains("~/.config/rusys/layout.toml"));
        assert!(text.contains("3 Cores ✗"));
        assert!(text.contains("EDIT: Processes"));
    }

    #[test]
    fn hiding_top_row_and_column_expands_remaining_panels() {
        let mut app = test_app();
        app.toggle_edit_mode();
        for panel in [
            PanelId::System,
            PanelId::Hardware,
            PanelId::CpuCores,
            PanelId::Disks,
            PanelId::Network,
        ] {
            app.edit_select_number(panel.number());
            app.edit_toggle_visibility();
        }
        app.exit_edit_mode();

        let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let buf = terminal.backend().buffer();
        let full_text: String = buf.content().iter().map(|cell| cell.symbol()).collect();

        assert!(full_text.contains("Processes"));
        assert!(!full_text.contains("Hardware"));
        assert!(!full_text.contains("CPU Cores"));
        assert!(!full_text.contains("Storage"));
        assert!(!full_text.contains("Network"));

        // Top band (y = 3, right under 3-row header) now belongs to expanded Processes panel
        let top_row_border: String = (0..120)
            .map(|x| buf.content()[3 * 120 + x].symbol())
            .collect();
        assert!(top_row_border.contains("Processes"));
        // Default rounded borders render rounded top-right corner at x = 119
        assert_eq!(buf.content()[3 * 120 + 119].symbol(), "╮");

        // Disabling rounded borders switches active panel back to thick square corner
        app.layout.rounded_borders = false;
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buf_sq = terminal.backend().buffer();
        assert_eq!(buf_sq.content()[3 * 120 + 119].symbol(), "┓");
    }

    #[test]
    fn manages_interactive_process_filtering() {
        let mut app = test_app();
        app.start_process_filter();
        assert!(app.is_filtering_processes);

        for ch in "nonexistent_proc_xyz".chars() {
            app.push_filter_char(ch);
        }
        assert!(app.filtered_processes().is_empty());
        assert_eq!(app.process_table_state.selected(), None);

        app.pop_filter_char();
        assert_eq!(app.process_query, "nonexistent_proc_xy");

        app.finish_process_filter();
        assert!(!app.is_filtering_processes);
        assert_eq!(app.process_query, "nonexistent_proc_xy");

        app.cancel_or_clear_process_filter();
        assert!(app.process_query.is_empty());
        assert!(!app.filtered_processes().is_empty());
    }

    #[test]
    fn sanitizes_control_chars_and_truncates_safely() {
        assert_eq!(
            super::sanitize_line("  Intel\t(R)\n  Core\r\n  i5  "),
            "Intel (R) Core i5"
        );
        assert_eq!(super::truncate_chars("abcdef", 10), "abcdef");
        assert_eq!(super::truncate_chars("abcdefghij", 7), "abcd...");
        assert_eq!(super::truncate_chars("abcdef", 2), "ab");
        assert_eq!(super::truncate_chars("abcdef", 0), "");
    }

    #[test]
    fn renders_cleanly_without_network_sparkline_collision() {
        let mut app = test_app();
        app.system.hostname = Some("very-long-macos-hostname-123456789.local".to_string());
        app.network.interfaces.truncate(1);
        if let Some(iface) = app.network.interfaces.first_mut() {
            iface.ip_addresses = vec![
                "IPv4: 127.0.0.1/8".to_string(),
                "IPv6: fe80::1234:5678:9abc:def0/64".to_string(),
            ];
            app.network_table_state.select(Some(0));
        }

        // Narrow terminal (no sparkline overlap, long hostname cleanly truncated)
        let mut narrow = Terminal::new(TestBackend::new(100, 24)).unwrap();
        narrow.draw(|frame| draw(frame, &mut app)).unwrap();
        let narrow_text: String = narrow
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(narrow_text.contains("RUSYS"));
        assert!(!narrow_text.contains("1RX 60s"));

        // Wide terminal (RX 60s sparkline active with explicit 2-column gap)
        let mut wide = Terminal::new(TestBackend::new(140, 30)).unwrap();
        wide.draw(|frame| draw(frame, &mut app)).unwrap();
        let buf = wide.backend().buffer();
        let rx_row = (0..30).find(|&y| {
            let line: String = (0..140)
                .map(|x| buf.content()[y * 140 + x].symbol())
                .collect();
            line.contains("RX 60s")
        });
        assert!(rx_row.is_some());
        if let Some(y) = rx_row {
            let line: String = (0..140)
                .map(|x| buf.content()[y * 140 + x].symbol())
                .collect();
            assert!(line.contains("  RX 60s"));
        }
    }

    #[test]
    fn horizontal_bars_render_single_percentage_and_truncate_line_safely() {
        let mut terminal = Terminal::new(TestBackend::new(50, 6)).unwrap();
        let items = vec![
            super::HorizontalBarItem {
                label: "/".to_string(),
                value_text: "31%".to_string(),
                ratio: 0.31,
                color: Color::Cyan,
                is_selected: true,
            },
            super::HorizontalBarItem {
                label: "/mnt/data".to_string(),
                value_text: "74%".to_string(),
                ratio: 0.74,
                color: Color::Yellow,
                is_selected: false,
            },
        ];
        terminal
            .draw(|frame| {
                super::render_horizontal_bars(
                    frame,
                    frame.area(),
                    " Storage Usage by Volume (%) [Expanded] ",
                    Color::Yellow,
                    true,
                    &items,
                    "No storage devices detected",
                );
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert_eq!(text.matches("31%").count(), 1);
        assert_eq!(text.matches("74%").count(), 1);
        assert!(text.contains("█"));
        assert!(text.contains("░"));

        let line = super::truncate_line(
            vec![
                Span::styled("R 12.8 MB/s", super::io_read_style(true)),
                Span::raw("  "),
                Span::styled("W 3.4 MB/s", super::io_write_style(true)),
            ],
            14,
        );
        let rendered: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(rendered.chars().count(), 14);
        assert!(rendered.ends_with("..."));
        assert_eq!(line.spans[0].style.fg, Some(Color::Green));
    }

    #[test]
    fn storage_panel_adapts_cleanly_across_terminal_widths() {
        let mut app = test_app();
        app.hardware.disks = vec![
            crate::hardware::DiskInfo {
                name: "/dev/nvme0n1p2".to_string(),
                mount_point: "/".to_string(),
                file_system: "ext4".to_string(),
                total: 500_000_000_000,
                used: 152_500_000_000,
                available: 347_500_000_000,
                io_read_speed: 12_500_000.0,
                io_write_speed: 3_200_000.0,
                io_total_read: 50_000_000_000,
                io_total_written: 20_000_000_000,
            },
            crate::hardware::DiskInfo {
                name: "overlay".to_string(),
                mount_point: "/usr/local/share/ca-certificates".to_string(),
                file_system: "overlay".to_string(),
                total: 1_000_000_000,
                used: 250_000_000,
                available: 750_000_000,
                io_read_speed: 0.0,
                io_write_speed: 0.0,
                io_total_read: 0,
                io_total_written: 0,
            },
        ];
        app.disk_table_state.select(Some(0));

        assert_eq!(super::format_bytes_short(0), "0B");
        assert_eq!(super::format_bytes_short(2 * 1024 * 1024 * 1024), "2.0G");
        assert_eq!(super::format_bytes_short(142 * 1024 * 1024 * 1024), "142G");
        assert_eq!(super::shorten_mount("/", 10), "/");
        assert_eq!(super::shorten_mount("/etc/resolv.conf", 14), "…/resolv.conf");

        for (w, expected_hdr, unexpected_hdr) in [
            (92, "Total", Some("Used/Total")),
            (62, "Used / Total", Some("Used/Total")),
            (40, "Used/Total", Some("FS")),
            (24, "Use", Some("Used/Total")),
        ] {
            let mut term = Terminal::new(TestBackend::new(w, 8)).unwrap();
            term.draw(|frame| {
                super::render_disks(
                    frame,
                    frame.area(),
                    &app.hardware,
                    &mut app.disk_table_state,
                    true,
                    false,
                    true,
                );
            })
            .unwrap();
            let text: String = term
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains(expected_hdr), "width {w} missing {expected_hdr}");
            if let Some(bad) = unexpected_hdr {
                assert!(!text.contains(bad), "width {w} unexpectedly had {bad}");
            }
        }
    }
}
