//! The list view: one line per simulation.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Cell, Paragraph, Row, Table};

use super::{App, fmt, health_style};
use crate::model::{Health, Sim, trend};
use crate::slurm::{Snapshot, short_state};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Col {
    Glyph,
    Name,
    Host,
    Group,
    State,
    Iter,
    Time,
    Pct,
    Speed,
    Eta,
    Wall,
    Upd,
    Cluster,
    Job,
    Res,
    Summary,
}

impl Col {
    pub fn header(self) -> &'static str {
        match self {
            Col::Glyph => "",
            Col::Name => "Name",
            Col::Host => "Host",
            Col::Group => "Group",
            Col::State => "State",
            Col::Iter => "Iter",
            Col::Time => "Time",
            Col::Pct => "%",
            Col::Speed => "Speed",
            Col::Eta => "ETA",
            Col::Wall => "Wall",
            Col::Upd => "Upd",
            Col::Cluster => "Cluster",
            Col::Job => "Job",
            Col::Res => "Res",
            Col::Summary => "Summary",
        }
    }

    /// The width, given the widest cell of the column (without the header)
    fn width(self, content: usize) -> Constraint {
        let fit = |max: usize| {
            let n = content.max(self.header().chars().count()).min(max);
            Constraint::Length(n as u16)
        };
        match self {
            Col::Glyph => Constraint::Length(1),
            Col::Name | Col::Summary => Constraint::Fill(1),
            Col::Host | Col::Cluster => fit(16),
            // Job ids have 6 to 8 digits, or more for array jobs
            Col::Job => fit(24),
            Col::Group => Constraint::Length(14),
            Col::State => Constraint::Length(11),
            Col::Iter => Constraint::Length(8),
            Col::Time => Constraint::Length(15),
            Col::Pct => Constraint::Length(4),
            Col::Speed => Constraint::Length(11),
            Col::Eta => Constraint::Length(5),
            Col::Wall => Constraint::Length(9),
            Col::Upd => Constraint::Length(4),
            Col::Res => Constraint::Length(9),
        }
    }

    /// Columns that give way first when the terminal is too narrow
    const DROP_ORDER: [Col; 9] = [
        Col::Res,
        Col::Wall,
        Col::Speed,
        Col::Iter,
        Col::Host,
        Col::Group,
        Col::Eta,
        Col::Cluster,
        Col::Job,
    ];

    /// Least useful width
    fn min_width(self, content: usize) -> u16 {
        match self.width(content) {
            Constraint::Length(n) => n,
            _ if self == Col::Summary => 24,
            _ => 16,
        }
    }

    /// Right-aligned in plain text
    fn numeric(self) -> bool {
        matches!(self, Col::Iter | Col::Pct | Col::Wall | Col::Upd)
    }
}

/// The columns to show: Group and Summary only if some simulation has one,
/// Cluster if some simulation's cluster is known (it runs on a remote host or
/// its status file names one), and Host only if they come from more than one
/// host that Cluster does not name
pub fn columns<'a>(sims: impl IntoIterator<Item = &'a Sim> + Clone) -> Vec<Col> {
    let mut cols = vec![Col::Glyph, Col::Name];
    let differ = |v: Vec<Option<&str>>| v.iter().any(|x| *x != v[0]);
    let clusters = sims.clone().into_iter().any(|s| s.cluster().is_some());
    let hosts = differ(
        sims.clone()
            .into_iter()
            .map(|s| s.host.as_deref())
            .collect(),
    );
    let unnamed = sims
        .clone()
        .into_iter()
        .any(|s| s.host.is_some() && s.cluster() != s.host.as_deref());
    if hosts && (unnamed || !clusters) {
        cols.push(Col::Host);
    }
    if sims.clone().into_iter().any(|s| s.st().group.is_some()) {
        cols.push(Col::Group);
    }
    cols.extend([
        Col::State,
        Col::Iter,
        Col::Time,
        Col::Pct,
        Col::Speed,
        Col::Eta,
        Col::Wall,
        Col::Upd,
    ]);
    if clusters {
        cols.push(Col::Cluster);
    }
    cols.extend([Col::Job, Col::Res]);
    if sims.into_iter().any(|s| !s.st().summary.is_empty()) {
        cols.push(Col::Summary);
    }
    cols
}

/// The text of one cell
pub fn cell(col: Col, sim: &Sim, h: Health, now: DateTime<Utc>, snap: Option<&Snapshot>) -> String {
    let st = sim.st();
    let p = &st.progress;
    let unit = p.time_unit.as_deref().unwrap_or("");
    match col {
        Col::Glyph => h.glyph().to_string(),
        Col::Name => sim.display_name(),
        Col::Host => sim.host.clone().unwrap_or_else(|| "local".into()),
        Col::Group => st.group.clone().unwrap_or_default(),
        Col::State => {
            let mut state = h.label().to_string();
            if sim.error.is_some() && sim.status.is_some() {
                // Showing an older parse
                state.push('!');
            }
            state
        }
        Col::Iter => p.iteration.map(|i| i.to_string()).unwrap_or_default(),
        Col::Time => match (p.time, p.time_end) {
            (Some(t), Some(e)) => format!("{}/{} {unit}", fmt::num(t), fmt::num(e)),
            (Some(t), None) => format!("{} {unit}", fmt::num(t)),
            _ => String::new(),
        },
        Col::Pct => sim
            .fraction()
            .map(|x| format!("{:.0}%", 100.0 * x))
            .unwrap_or_default(),
        Col::Speed => match sim.speed() {
            Some((s, avg)) => {
                let unit = p.speed_unit.clone().unwrap_or_else(|| {
                    if unit.is_empty() {
                        "/h".into()
                    } else {
                        format!("{unit}/h")
                    }
                });
                format!("{}{} {unit}", if avg { "~" } else { "" }, fmt::num(s))
            }
            None => String::new(),
        },
        Col::Eta => match sim.eta().filter(|_| !h.is_done()) {
            Some((eta, avg)) => format!("{}{}", if avg { "~" } else { "" }, fmt::age(eta)),
            None => String::new(),
        },
        Col::Wall => match (p.walltime, p.walltime_limit) {
            (Some(w), Some(l)) if l > 0.0 => format!("{}/{}", fmt::age(w), fmt::age(l)),
            (Some(w), _) => fmt::age(w),
            _ => String::new(),
        },
        Col::Upd => sim.age(now).map(fmt::age).unwrap_or_default(),
        // Without a cluster, the simulation is in a local directory
        Col::Cluster => sim.cluster().unwrap_or("local").to_string(),
        Col::Job => match sim.shown_job() {
            Some((id, n, next)) => {
                let state = match snap.map(|s| s.find(id)) {
                    Some(Some(j)) => short_state(&j.state).to_string(),
                    Some(None) => "gone".into(),
                    None if next => "next".into(),
                    None => String::new(),
                };
                let mut parts = vec![id.to_string()];
                if !state.is_empty() {
                    parts.push(state);
                }
                if n > 1 {
                    parts.push(format!("#{n}"));
                }
                parts.join(" ")
            }
            None => String::new(),
        },
        Col::Res => {
            let r = &st.resources;
            let mut res = Vec::new();
            if let Some(n) = r.nodes {
                res.push(format!("{n}n"));
            }
            if let Some(t) = r.tasks.filter(|t| *t > 1) {
                res.push(format!("{t}p"));
            }
            if let Some(t) = r.threads {
                res.push(format!("{t}t"));
            }
            if let Some(g) = r.gpus.filter(|g| *g > 0) {
                res.push(format!("{g}g"));
            }
            res.join(" ")
        }
        Col::Summary => summary_text(sim),
    }
}

/// The widths of the columns `cols`, whose widest cells are `content`: the
/// name as wide as the longest, so that the numbers follow it closely, and
/// what is left to Summary, the last column, or empty at the right
fn widths(cols: &[Col], content: &[usize], total: u16) -> Vec<Constraint> {
    let others: u16 = cols
        .iter()
        .zip(content)
        .filter(|(c, _)| **c != Col::Name)
        .map(|(c, n)| c.min_width(*n) + 1)
        .sum();
    let room = total.saturating_sub(others + 1).max(Col::Name.min_width(0));
    cols.iter()
        .zip(content)
        .map(|(c, n)| match c {
            Col::Name => {
                let n = (*n).max(c.header().len()).min(room as usize);
                Constraint::Length(n as u16)
            }
            _ => c.width(*n),
        })
        .collect()
}

/// Pads the job ids in the Job column of `rows` to one width, so that the job
/// states after them line up
fn align_jobs(cols: &[Col], rows: &mut [Vec<String>]) {
    let Some(j) = cols.iter().position(|c| *c == Col::Job) else {
        return;
    };
    let id_width = |s: &str| s.split(' ').next().unwrap_or("").chars().count();
    let width = rows.iter().map(|r| id_width(&r[j])).max().unwrap_or(0);
    for r in rows {
        let cell = &mut r[j];
        if let Some(rest) = cell.find(' ').map(|k| cell.split_off(k)) {
            let pad = width - id_width(cell);
            cell.push_str(&" ".repeat(pad));
            cell.push_str(&rest);
        }
    }
}

/// `ham_l2 3.4e-5↑  M_irr 0.9452`
pub fn summary_text(sim: &Sim) -> String {
    let items: Vec<String> = sim
        .summary()
        .iter()
        .map(|it| {
            let unit = it
                .value
                .unit
                .as_deref()
                .map(|u| format!(" {u}"))
                .unwrap_or_default();
            let arrow = it
                .history
                .and_then(trend)
                .map(String::from)
                .unwrap_or_default();
            format!("{} {}{unit}{arrow}", it.label, fmt::value(&it.value.value))
        })
        .collect();
    items.join("  ")
}

/// Plain-text table (for `--print`), with the Slurm snapshot of each host
pub fn text(
    sims: &[Sim],
    rows: &[(usize, Health)],
    now: DateTime<Utc>,
    snaps: &HashMap<Option<String>, Snapshot>,
) -> String {
    let cols = columns(rows.iter().map(|(i, _)| &sims[*i]));
    let mut table: Vec<Vec<String>> = vec![cols.iter().map(|c| c.header().to_string()).collect()];
    table.extend(rows.iter().map(|(i, h)| {
        let sim = &sims[*i];
        cols.iter()
            .map(|c| cell(*c, sim, *h, now, sim.snap(snaps.get(&sim.host))))
            .collect()
    }));
    align_jobs(&cols, &mut table[1..]);
    let mut width = vec![0usize; cols.len()];
    for row in &table {
        for (w, c) in width.iter_mut().zip(row) {
            *w = (*w).max(c.chars().count());
        }
    }
    for (w, c) in width.iter_mut().zip(&cols) {
        match c {
            Col::Name => *w = (*w).min(40),
            Col::Group => *w = (*w).min(24),
            _ => {}
        }
    }
    let mut out = String::new();
    for row in &table {
        let mut line = String::new();
        for (j, c) in row.iter().enumerate() {
            let c = fmt::trunc(c, width[j]);
            let pad = width[j] - c.chars().count();
            if j > 0 {
                line.push_str("  ");
            }
            if cols[j].numeric() {
                line.push_str(&" ".repeat(pad));
                line.push_str(&c);
            } else {
                line.push_str(&c);
                line.push_str(&" ".repeat(pad));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

pub fn draw(app: &mut App, f: &mut Frame, area: Rect) {
    let vis = app.visible();
    if vis.is_empty() {
        let msg = if app.sims.is_empty() {
            let looking = app
                .sources
                .iter()
                .any(|s| s.scan.done.is_none() && s.disconnected.is_none());
            if looking {
                "Looking for simulations…".to_string()
            } else {
                format!(
                    "No simulations (no {} files) found below {}",
                    crate::format::STATUS_FILE,
                    app.cfg.root_names().join(", ")
                )
            }
        } else {
            "No simulations match the current filter".to_string()
        };
        f.render_widget(Paragraph::new(Line::from(msg).dim()), area);
        return;
    }
    let now = Utc::now();
    let all = columns(vis.iter().map(|(i, _)| &app.sims[*i]));
    let mut texts: Vec<Vec<String>> = vis
        .iter()
        .map(|(i, h)| {
            let sim = &app.sims[*i];
            let snap = app.snap(sim);
            all.iter().map(|c| cell(*c, sim, *h, now, snap)).collect()
        })
        .collect();
    align_jobs(&all, &mut texts);
    let content: Vec<usize> = (0..all.len())
        .map(|j| {
            texts
                .iter()
                .map(|r| r[j].chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut keep: Vec<usize> = (0..all.len()).collect();
    let needed =
        |keep: &[usize]| -> u16 { keep.iter().map(|&j| all[j].min_width(content[j]) + 1).sum() };
    for drop in Col::DROP_ORDER {
        if needed(&keep) <= area.width {
            break;
        }
        keep.retain(|&j| all[j] != drop);
    }
    // A faint background on every other row, to follow a row across a wide window
    let stripe = app
        .cfg
        .stripes
        .map(|[r, g, b]| Style::new().bg(Color::Rgb(r, g, b)));
    let rows: Vec<Row> = vis
        .iter()
        .zip(texts)
        .enumerate()
        .map(|(k, ((_, h), mut text))| {
            let hs = health_style(*h);
            let row = Row::new(keep.iter().map(|&j| {
                let cell = Cell::from(std::mem::take(&mut text[j]));
                match all[j] {
                    Col::Glyph | Col::State => cell.style(hs),
                    Col::Name => cell.bold(),
                    Col::Host | Col::Group | Col::Cluster => cell.dim(),
                    _ => cell,
                }
            }));
            match stripe {
                Some(st) if k % 2 == 1 => row.style(st),
                _ => row,
            }
        })
        .collect();
    let cols: Vec<Col> = keep.iter().map(|&j| all[j]).collect();
    let table = Table::new(
        rows,
        widths(
            &cols,
            &keep.iter().map(|&j| content[j]).collect::<Vec<_>>(),
            area.width,
        ),
    )
    .header(
        Row::new(cols.iter().map(|c| c.header()))
            .style(Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)),
    )
    .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
    .column_spacing(1);
    let pos = app.selected_pos(&vis);
    app.table_state.select(pos);
    f.render_stateful_widget(table, area, &mut app.table_state);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_fits_its_content() {
        let cols = [Col::Glyph, Col::Name, Col::State, Col::Iter, Col::Summary];
        let w = widths(&cols, &[1, 10, 7, 3, 30], 200);
        assert_eq!(w[1], Constraint::Length(10));
        assert_eq!(w[4], Constraint::Fill(1));
        // too narrow for the whole name: what is left, but at least as much as before
        let w = widths(&cols, &[1, 100, 7, 3, 30], 80);
        assert_eq!(w[1], Constraint::Length(80 - (2 + 12 + 9 + 25) - 1));
        let w = widths(&cols, &[1, 100, 7, 3, 30], 40);
        assert_eq!(w[1], Constraint::Length(16));
    }

    #[test]
    fn job_states_line_up() {
        let mut rows: Vec<Vec<String>> = ["27444520 PD", "598661 gone #2", "598662", ""]
            .iter()
            .map(|j| vec!["x".to_string(), j.to_string()])
            .collect();
        align_jobs(&[Col::Name, Col::Job], &mut rows);
        let jobs: Vec<&str> = rows.iter().map(|r| r[1].as_str()).collect();
        assert_eq!(jobs, ["27444520 PD", "598661   gone #2", "598662", ""]);
    }
}
