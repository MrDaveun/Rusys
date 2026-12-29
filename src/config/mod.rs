use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum PanelId {
    System,
    Hardware,
    CpuCores,
    Processes,
    Disks,
    Network,
}

impl PanelId {
    pub const ALL: [PanelId; 6] = [
        Self::System,
        Self::Hardware,
        Self::CpuCores,
        Self::Processes,
        Self::Disks,
        Self::Network,
    ];

    pub fn index(self) -> usize {
        match self {
            Self::System => 0,
            Self::Hardware => 1,
            Self::CpuCores => 2,
            Self::Processes => 3,
            Self::Disks => 4,
            Self::Network => 5,
        }
    }

    pub fn number(self) -> usize {
        self.index() + 1
    }

    pub fn from_number(num: usize) -> Option<Self> {
        Self::ALL.get(num.checked_sub(1)?).copied()
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Hardware => "hardware",
            Self::CpuCores => "cpu_cores",
            Self::Processes => "processes",
            Self::Disks => "storage",
            Self::Network => "network",
        }
    }

    pub fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "system" | "sys" => Some(Self::System),
            "hardware" | "hw" => Some(Self::Hardware),
            "cpu_cores" | "cpucores" | "cores" => Some(Self::CpuCores),
            "processes" | "procs" | "process" => Some(Self::Processes),
            "storage" | "disks" | "disk" => Some(Self::Disks),
            "network" | "net" => Some(Self::Network),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Hardware => "Hardware",
            Self::CpuCores => "CPU Cores",
            Self::Processes => "Processes",
            Self::Disks => "Storage",
            Self::Network => "Network",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::System => "Sys",
            Self::Hardware => "HW",
            Self::CpuCores => "Cores",
            Self::Processes => "Procs",
            Self::Disks => "Disks",
            Self::Network => "Net",
        }
    }

    pub fn default_zone(self) -> LayoutZone {
        match self {
            Self::System | Self::Hardware | Self::CpuCores => LayoutZone::TopRow,
            Self::Processes => LayoutZone::BottomLeft,
            Self::Disks | Self::Network => LayoutZone::BottomRight,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayoutZone {
    TopRow,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MoveDir {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct DashboardLayout {
    pub top_row: Vec<PanelId>,
    pub bottom_left: Vec<PanelId>,
    pub bottom_right: Vec<PanelId>,
    pub rounded_borders: bool,
    hidden: [bool; 6],
}

impl Default for DashboardLayout {
    fn default() -> Self {
        Self {
            top_row: vec![PanelId::System, PanelId::Hardware, PanelId::CpuCores],
            bottom_left: vec![PanelId::Processes],
            bottom_right: vec![PanelId::Disks, PanelId::Network],
            rounded_borders: true,
            hidden: [false; 6],
        }
    }
}

impl DashboardLayout {
    pub fn is_visible(&self, panel: PanelId) -> bool {
        !self.hidden[panel.index()]
    }

    pub fn visible_count(&self) -> usize {
        self.hidden.iter().filter(|&&is_hidden| !is_hidden).count()
    }

    pub fn toggle_visible(&mut self, panel: PanelId) -> Result<bool, &'static str> {
        let idx = panel.index();
        if !self.hidden[idx] && self.visible_count() <= 1 {
            return Err("At least 1 panel must stay visible");
        }
        self.hidden[idx] = !self.hidden[idx];
        Ok(!self.hidden[idx])
    }

    pub fn toggle_rounded_borders(&mut self) -> bool {
        self.rounded_borders = !self.rounded_borders;
        self.rounded_borders
    }

    pub fn visible_in(&self, zone: LayoutZone) -> Vec<PanelId> {
        self.zone_vec(zone)
            .iter()
            .copied()
            .filter(|panel| self.is_visible(*panel))
            .collect()
    }

    pub fn all_visible_ordered(&self) -> Vec<PanelId> {
        let mut out = Vec::with_capacity(PanelId::ALL.len());
        for zone in [
            LayoutZone::TopRow,
            LayoutZone::BottomLeft,
            LayoutZone::BottomRight,
        ] {
            for &panel in self.zone_vec(zone) {
                if self.is_visible(panel) {
                    out.push(panel);
                }
            }
        }
        out
    }

    pub fn locate(&self, panel: PanelId) -> Option<(LayoutZone, usize)> {
        for zone in [
            LayoutZone::TopRow,
            LayoutZone::BottomLeft,
            LayoutZone::BottomRight,
        ] {
            if let Some(pos) = self.zone_vec(zone).iter().position(|&p| p == panel) {
                return Some((zone, pos));
            }
        }
        None
    }

    pub fn move_panel(&mut self, panel: PanelId, dir: MoveDir) -> Result<bool, &'static str> {
        if !self.is_visible(panel) {
            return Err("Show panel (Space) before moving");
        }

        let Some((zone, raw_idx)) = self.locate(panel) else {
            return Ok(false);
        };

        match (zone, dir) {
            (LayoutZone::TopRow, MoveDir::Left) => {
                Ok(self.swap_with_prev_visible(LayoutZone::TopRow, raw_idx))
            }
            (LayoutZone::TopRow, MoveDir::Right) => {
                Ok(self.swap_with_next_visible(LayoutZone::TopRow, raw_idx))
            }
            (LayoutZone::TopRow, MoveDir::Up) => Ok(false),
            (LayoutZone::TopRow, MoveDir::Down) => {
                let top_vis = self.visible_in(LayoutZone::TopRow);
                let vis_pos = top_vis.iter().position(|&p| p == panel).unwrap_or(0);
                let target_zone = if top_vis.len() >= 2 && vis_pos + 1 == top_vis.len() {
                    LayoutZone::BottomRight
                } else {
                    LayoutZone::BottomLeft
                };
                self.remove_panel(zone, raw_idx);
                self.zone_vec_mut(target_zone).insert(0, panel);
                Ok(true)
            }

            (LayoutZone::BottomLeft, MoveDir::Up) => {
                if self.swap_with_prev_visible(LayoutZone::BottomLeft, raw_idx) {
                    Ok(true)
                } else {
                    self.remove_panel(zone, raw_idx);
                    self.top_row.insert(0, panel);
                    Ok(true)
                }
            }
            (LayoutZone::BottomLeft, MoveDir::Down) => {
                Ok(self.swap_with_next_visible(LayoutZone::BottomLeft, raw_idx))
            }
            (LayoutZone::BottomLeft, MoveDir::Left) => Ok(false),
            (LayoutZone::BottomLeft, MoveDir::Right) => {
                Ok(self.move_or_swap_horizontal(
                    panel,
                    LayoutZone::BottomLeft,
                    LayoutZone::BottomRight,
                ))
            }

            (LayoutZone::BottomRight, MoveDir::Up) => {
                if self.swap_with_prev_visible(LayoutZone::BottomRight, raw_idx) {
                    Ok(true)
                } else {
                    self.remove_panel(zone, raw_idx);
                    self.top_row.push(panel);
                    Ok(true)
                }
            }
            (LayoutZone::BottomRight, MoveDir::Down) => {
                Ok(self.swap_with_next_visible(LayoutZone::BottomRight, raw_idx))
            }
            (LayoutZone::BottomRight, MoveDir::Right) => Ok(false),
            (LayoutZone::BottomRight, MoveDir::Left) => {
                Ok(self.move_or_swap_horizontal(
                    panel,
                    LayoutZone::BottomRight,
                    LayoutZone::BottomLeft,
                ))
            }
        }
    }

    pub fn normalize(&mut self) {
        let mut seen = [false; 6];
        for zone in [
            LayoutZone::TopRow,
            LayoutZone::BottomLeft,
            LayoutZone::BottomRight,
        ] {
            let list = self.zone_vec_mut(zone);
            list.retain(|&panel| {
                let idx = panel.index();
                if seen[idx] {
                    false
                } else {
                    seen[idx] = true;
                    true
                }
            });
        }

        for panel in PanelId::ALL {
            if !seen[panel.index()] {
                self.zone_vec_mut(panel.default_zone()).push(panel);
            }
        }

        if self.visible_count() == 0 {
            let fallback = self
                .all_first_panel()
                .unwrap_or(PanelId::Processes);
            self.hidden[fallback.index()] = false;
        }
    }

    pub fn to_toml_string(&self) -> String {
        let format_list = |panels: &[PanelId]| -> String {
            let items: Vec<String> = panels.iter().map(|p| format!("\"{}\"", p.as_key())).collect();
            format!("[{}]", items.join(", "))
        };
        let hidden_list: Vec<PanelId> = PanelId::ALL
            .iter()
            .copied()
            .filter(|p| !self.is_visible(*p))
            .collect();

        format!(
            "# Rusys dashboard layout configuration\n\
             # Press 'e' inside Rusys to customize interactively.\n\
             top_row = {}\n\
             bottom_left = {}\n\
             bottom_right = {}\n\
             hidden = {}\n\
             rounded_borders = {}\n",
            format_list(&self.top_row),
            format_list(&self.bottom_left),
            format_list(&self.bottom_right),
            format_list(&hidden_list),
            self.rounded_borders,
        )
    }

    pub fn from_toml_str(input: &str) -> Result<Self, String> {
        let mut layout = Self {
            top_row: Vec::new(),
            bottom_left: Vec::new(),
            bottom_right: Vec::new(),
            rounded_borders: true,
            hidden: [false; 6],
        };
        let mut parsed_any = false;

        for raw_line in input.lines() {
            let line = strip_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let raw_val = value.trim();

            match key {
                "top_row" => {
                    let items = parse_string_array(raw_val)?;
                    layout.top_row = items
                        .iter()
                        .filter_map(|s| PanelId::from_key(s))
                        .collect();
                    parsed_any = true;
                }
                "bottom_left" => {
                    let items = parse_string_array(raw_val)?;
                    layout.bottom_left = items
                        .iter()
                        .filter_map(|s| PanelId::from_key(s))
                        .collect();
                    parsed_any = true;
                }
                "bottom_right" => {
                    let items = parse_string_array(raw_val)?;
                    layout.bottom_right = items
                        .iter()
                        .filter_map(|s| PanelId::from_key(s))
                        .collect();
                    parsed_any = true;
                }
                "hidden" => {
                    let items = parse_string_array(raw_val)?;
                    for s in items {
                        if let Some(panel) = PanelId::from_key(&s) {
                            layout.hidden[panel.index()] = true;
                        }
                    }
                    parsed_any = true;
                }
                "rounded_borders" => {
                    match raw_val.to_ascii_lowercase().as_str() {
                        "true" => layout.rounded_borders = true,
                        "false" => layout.rounded_borders = false,
                        other => {
                            return Err(format!("Expected boolean for rounded_borders, got '{}'", other));
                        }
                    }
                    parsed_any = true;
                }
                _ => {}
            }
        }

        if !parsed_any {
            return Err("No layout settings found in config".to_string());
        }

        layout.normalize();
        Ok(layout)
    }

    fn all_first_panel(&self) -> Option<PanelId> {
        self.top_row
            .first()
            .or_else(|| self.bottom_left.first())
            .or_else(|| self.bottom_right.first())
            .copied()
    }

    fn zone_vec(&self, zone: LayoutZone) -> &Vec<PanelId> {
        match zone {
            LayoutZone::TopRow => &self.top_row,
            LayoutZone::BottomLeft => &self.bottom_left,
            LayoutZone::BottomRight => &self.bottom_right,
        }
    }

    fn zone_vec_mut(&mut self, zone: LayoutZone) -> &mut Vec<PanelId> {
        match zone {
            LayoutZone::TopRow => &mut self.top_row,
            LayoutZone::BottomLeft => &mut self.bottom_left,
            LayoutZone::BottomRight => &mut self.bottom_right,
        }
    }

    fn remove_panel(&mut self, zone: LayoutZone, idx: usize) {
        let list = self.zone_vec_mut(zone);
        if idx < list.len() {
            list.remove(idx);
        }
    }

    fn swap_with_prev_visible(&mut self, zone: LayoutZone, raw_idx: usize) -> bool {
        let prev_idx = {
            let list = self.zone_vec(zone);
            (0..raw_idx)
                .rev()
                .find(|&i| self.is_visible(list[i]))
        };
        if let Some(prev) = prev_idx {
            self.zone_vec_mut(zone).swap(prev, raw_idx);
            true
        } else {
            false
        }
    }

    fn swap_with_next_visible(&mut self, zone: LayoutZone, raw_idx: usize) -> bool {
        let next_idx = {
            let list = self.zone_vec(zone);
            ((raw_idx + 1)..list.len()).find(|&i| self.is_visible(list[i]))
        };
        if let Some(next) = next_idx {
            self.zone_vec_mut(zone).swap(raw_idx, next);
            true
        } else {
            false
        }
    }

    fn move_or_swap_horizontal(
        &mut self,
        panel: PanelId,
        from_zone: LayoutZone,
        to_zone: LayoutZone,
    ) -> bool {
        let Some((_, from_raw_idx)) = self.locate(panel) else {
            return false;
        };
        let from_vis = self.visible_in(from_zone);
        let to_vis = self.visible_in(to_zone);
        let vis_pos = from_vis.iter().position(|&p| p == panel).unwrap_or(0);

        if from_vis.len() == 1 && !to_vis.is_empty() {
            let partner = to_vis[vis_pos.min(to_vis.len() - 1)];
            if let Some((_, partner_raw_idx)) = self.locate(partner) {
                self.zone_vec_mut(from_zone)[from_raw_idx] = partner;
                self.zone_vec_mut(to_zone)[partner_raw_idx] = panel;
                return true;
            }
        }

        self.remove_panel(from_zone, from_raw_idx);
        let insert_idx = vis_pos.min(self.zone_vec(to_zone).len());
        self.zone_vec_mut(to_zone).insert(insert_idx, panel);
        true
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn parse_string_array(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
        return Err(format!("Expected array syntax in '{}'", trimmed));
    }
    let inner = &trimmed[1..trimmed.len() - 1];
    let mut items = Vec::new();
    for part in inner.split(',') {
        let token = part.trim();
        if token.is_empty() {
            continue;
        }
        let unquoted = token
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| token.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(token);
        items.push(unquoted.to_string());
    }
    Ok(items)
}

pub fn default_config_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = env::var_os("APPDATA").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(appdata).join("rusys").join("layout.toml"));
        }
        if let Some(profile) = env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
            return Some(
                PathBuf::from(profile)
                    .join("AppData")
                    .join("Roaming")
                    .join("rusys")
                    .join("layout.toml"),
            );
        }
        None
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
            return Some(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("rusys")
                    .join("layout.toml"),
            );
        }
        None
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(xdg).join("rusys").join("layout.toml"));
        }
        if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
            return Some(
                PathBuf::from(home)
                    .join(".config")
                    .join("rusys")
                    .join("layout.toml"),
            );
        }
        None
    }
}

pub fn display_config_path(path: Option<&Path>) -> String {
    let Some(path) = path else {
        return "in-memory (no config directory)".to_string();
    };

    if let Some(home) = env::var_os("HOME").filter(|v| !v.is_empty()) {
        let home_path = PathBuf::from(home);
        if let Ok(rel) = path.strip_prefix(&home_path) {
            return format!("~/{}", rel.display());
        }
    }

    path.display().to_string()
}

pub fn load_or_default(path: Option<&Path>) -> (DashboardLayout, String) {
    let Some(path) = path else {
        return (DashboardLayout::default(), "Default (no config path)".to_string());
    };

    match fs::read_to_string(path) {
        Ok(content) => match DashboardLayout::from_toml_str(&content) {
            Ok(layout) => (layout, "Loaded".to_string()),
            Err(_) => (DashboardLayout::default(), "Invalid config, using default".to_string()),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            (DashboardLayout::default(), "Default (auto-saves on edit)".to_string())
        }
        Err(_) => (DashboardLayout::default(), "Unreadable config, using default".to_string()),
    }
}

pub fn save_to_path(path: Option<&Path>, layout: &DashboardLayout) -> Result<(), String> {
    let Some(path) = path else {
        return Err("No writable config directory".to_string());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Save failed: {}", e))?;
    }
    fs::write(path, layout.to_toml_string()).map_err(|e| format!("Save failed: {}", e))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{
        default_config_path, display_config_path, load_or_default, save_to_path, DashboardLayout,
        LayoutZone, MoveDir, PanelId,
    };

    fn unique_temp_file(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("rusys_test_{}_{}", name, nanos))
            .join("layout.toml")
    }

    #[test]
    fn serializes_and_deserializes_layout_round_trip() {
        let mut layout = DashboardLayout::default();
        layout.toggle_visible(PanelId::Disks).unwrap();
        layout.move_panel(PanelId::Processes, MoveDir::Right).unwrap();
        assert!(layout.rounded_borders);
        assert!(!layout.toggle_rounded_borders());

        let serialized = layout.to_toml_string();
        let parsed = DashboardLayout::from_toml_str(&serialized).unwrap();

        assert_eq!(parsed, layout);
        assert!(!parsed.is_visible(PanelId::Disks));
        assert!(!parsed.rounded_borders);
        assert_eq!(parsed.locate(PanelId::Processes).unwrap().0, LayoutZone::BottomRight);
    }

    #[test]
    fn legacy_config_without_rounded_borders_defaults_to_true() {
        let legacy = r#"
            top_row = ["system", "hardware", "cpu_cores"]
            bottom_left = ["processes"]
            bottom_right = ["storage", "network"]
            hidden = []
        "#;
        let parsed = DashboardLayout::from_toml_str(legacy).unwrap();
        assert!(parsed.rounded_borders);
    }

    #[test]
    fn recovers_missing_or_duplicate_panels_and_prevents_all_hidden() {
        let partial = r#"
            top_row = ["processes", "processes"]
            bottom_left = []
            bottom_right = ["network"]
            hidden = ["system", "hardware", "cpu_cores", "processes", "storage", "network"]
        "#;

        let layout = DashboardLayout::from_toml_str(partial).unwrap();
        assert_eq!(layout.all_visible_ordered().len(), layout.visible_count());
        assert!(layout.visible_count() >= 1);

        // Every panel appears exactly once across the 3 zones
        for panel in PanelId::ALL {
            assert!(layout.locate(panel).is_some());
        }
        let total_entries =
            layout.top_row.len() + layout.bottom_left.len() + layout.bottom_right.len();
        assert_eq!(total_entries, 6);
    }

    #[test]
    fn prevents_hiding_last_visible_panel() {
        let mut layout = DashboardLayout::default();
        for panel in [
            PanelId::System,
            PanelId::Hardware,
            PanelId::CpuCores,
            PanelId::Disks,
            PanelId::Network,
        ] {
            assert!(layout.toggle_visible(panel).is_ok());
        }
        assert_eq!(layout.visible_count(), 1);
        assert!(layout.toggle_visible(PanelId::Processes).is_err());
        assert!(layout.is_visible(PanelId::Processes));
    }

    #[test]
    fn swaps_and_moves_panels_across_zones() {
        let mut layout = DashboardLayout::default();

        // Horizontal swap inside TopRow
        assert!(layout.move_panel(PanelId::System, MoveDir::Right).unwrap());
        assert_eq!(
            layout.top_row,
            vec![PanelId::Hardware, PanelId::System, PanelId::CpuCores]
        );

        // Horizontal swap between single-item BottomLeft and BottomRight
        assert!(layout.move_panel(PanelId::Processes, MoveDir::Right).unwrap());
        assert_eq!(layout.bottom_left, vec![PanelId::Disks]);
        assert_eq!(layout.bottom_right, vec![PanelId::Processes, PanelId::Network]);

        // Vertical promotion from BottomLeft to TopRow
        assert!(layout.move_panel(PanelId::Disks, MoveDir::Up).unwrap());
        assert!(layout.bottom_left.is_empty());
        assert_eq!(layout.top_row.first(), Some(&PanelId::Disks));
    }

    #[test]
    fn saves_and_loads_from_disk_path() {
        let path = unique_temp_file("save_load");
        let mut layout = DashboardLayout::default();
        layout.toggle_visible(PanelId::Network).unwrap();

        save_to_path(Some(&path), &layout).unwrap();
        let (loaded, status) = load_or_default(Some(&path));
        assert_eq!(loaded, layout);
        assert_eq!(status, "Loaded");

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn resolves_platform_config_path_and_display() {
        if let Some(path) = default_config_path() {
            assert!(path.ends_with("layout.toml"));
            let label = display_config_path(Some(&path));
            assert!(label.contains("layout.toml"));
        }
    }
}
