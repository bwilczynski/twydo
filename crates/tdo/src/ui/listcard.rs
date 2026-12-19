use super::{dim, overlay_rect, theme, truncate};
use crate::lineedit;
use crate::listform::{ListField, ListForm};
use ratatui::{
    Frame,
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

/// The card's width before it is fitted to the screen.
const WIDTH: u16 = 76;
const PRESETS: &str = "  (Left/Right: presets)";

pub fn render(f: &mut Frame, area: Rect, form: &ListForm) {
    // Text width inside the border, after the `› ` marker.
    let inner = (WIDTH.min(area.width.saturating_sub(2)) as usize).saturating_sub(4);
    let accent = theme::accent();
    // A text field on one line: focused, with its cursor in view; otherwise cut to fit.
    let value = |label: &str, text: &str, field: ListField| -> Vec<Span<'static>> {
        let w = inner.saturating_sub(label.width());
        if form.focus == field && w == 0 {
            // No cell left for the value: the label cut to fit, so the row stays one line.
            vec![Span::styled(truncate(label, inner), accent)]
        } else if form.focus == field {
            let mut out = vec![Span::styled(label.to_string(), accent)];
            out.extend(lineedit::window(text, form.caret(), w).spans(accent));
            out
        } else {
            let text = format!("{label}{}", truncate(text, w));
            vec![Span::raw(truncate(&text, inner))]
        }
    };
    let width = |spans: &[Span]| spans.iter().map(|s| s.content.width()).sum::<usize>();
    let mut lines = vec![Line::styled(
        truncate(&format!("ID: {}", form.id), inner + 2),
        dim(),
    )];
    for field in form.fields() {
        let selected = field == form.focus;
        let action = |text: &str| {
            // One line each, so the scroll below can count rows.
            let text = truncate(text, inner);
            vec![if selected {
                Span::styled(text, accent)
            } else {
                Span::raw(text)
            }]
        };
        let text = match field {
            ListField::Name => value("Name: ", &form.name, field),
            ListField::Color => {
                let mut t = value("Color: ", &form.color, field);
                if width(&t) + PRESETS.width() <= inner {
                    t.push(Span::styled(
                        PRESETS,
                        if selected { accent } else { Default::default() },
                    ));
                }
                t
            }
            ListField::Save => action("Save to CalDAV"),
            ListField::Archive => action(if form.original.as_ref().is_some_and(|s| s.archived) {
                "Unarchive on this desktop"
            } else {
                "Archive on this desktop"
            }),
            ListField::Delete => action("Preview deletion from CalDAV and all devices…"),
            ListField::Reconcile => action("Check pending save"),
            ListField::KeepServer => action("Keep server values"),
        };
        let mut line = vec![Span::raw(if selected { "› " } else { "  " })];
        line.extend(text);
        lines.push(Line::from(line));
    }
    if form.operation.is_some() {
        if let Some(name) = &form.requested_name {
            lines.push(Line::raw(format!("Requested name: {name}")));
        }
        if let Some(color) = &form.requested_color {
            lines.push(Line::raw(format!("Requested color: {color}")));
        }
    }
    if let Some(order) = form.requested_order {
        lines.push(Line::raw(format!("Requested position: {order}")));
    }
    if let Some((name, color, order)) = &form.server_values {
        if form.requested_name.is_some() || name.is_some() {
            lines.push(Line::raw(format!(
                "Server name: {}",
                name.as_deref().unwrap_or("(none)")
            )));
        }
        if form.requested_color.is_some() || color.is_some() {
            lines.push(Line::raw(format!(
                "Server color: {}",
                color.as_deref().unwrap_or("(none)")
            )));
        }
        // Unknown (an older record) shows nothing; absent says Keep Server removes the position.
        if let Some(order) = order {
            lines.push(Line::raw(format!(
                "Server position: {}",
                order.as_deref().unwrap_or("(none)")
            )));
        }
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        "Archive is local; Save applies immediately, including when sync is off.",
        dim(),
    ));
    if form.original.is_some() {
        lines.push(Line::styled(
            "Rename and color are best-effort: a save can overwrite a simultaneous change made on another device.",
            dim(),
        ));
    }
    if form.busy {
        lines.push(Line::styled("Working…", theme::accent()));
    }
    if let Some(notice) = &form.notice {
        lines.push(Line::raw(notice.clone()));
    }
    if let Some(error) = &form.error {
        lines.push(Line::styled(error.clone(), theme::warning()));
    }
    let rect = overlay_rect(
        area,
        WIDTH,
        (lines.len() * 2 + 2).min(u16::MAX as usize) as u16,
    );
    // The ID and the fields are one line each, so a short card scrolls by lines to keep the
    // focused field in view.
    let focused = 1 + form
        .fields()
        .iter()
        .position(|f| *f == form.focus)
        .unwrap_or(0);
    let scroll = (focused + 1).saturating_sub(rect.height.saturating_sub(2) as usize);
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((scroll.min(u16::MAX as usize) as u16, 0))
            .block(Block::bordered().border_type(BorderType::Rounded).title(
                if form.original.is_none() && form.operation.is_none() {
                    " New list "
                } else {
                    " Manage list "
                },
            )),
        rect,
    );
}

pub fn backups(f: &mut Frame, area: Rect, panel: &crate::app::CollectionBackups) {
    let mut lines = vec![
        Line::raw("Raw collection snapshots; separate from task undo and :recover."),
        Line::raw("j/k select · Esc close · :export-list-backup <id> <new directory>"),
        Line::raw(""),
    ];
    if panel.backups.is_empty() {
        lines.push(Line::styled("No completed collection backups", dim()));
    }
    for (index, b) in panel.backups.iter().enumerate() {
        lines.push(Line::styled(
            format!(
                "{} {} · {} ({}) · {} remote / {} local files",
                if index == panel.cursor { "›" } else { " " },
                b.backup,
                b.name,
                b.collection,
                b.resources,
                b.local_files
            ),
            if index == panel.cursor {
                theme::accent()
            } else {
                Default::default()
            },
        ));
    }
    lines.push(Line::raw(
        "All raw resources remain exportable. Collection restore awaits lifecycle verification.",
    ));
    let rect = overlay_rect(area, 110, area.height.saturating_sub(4).min(30));
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .scroll((
                panel
                    .cursor
                    .saturating_sub(rect.height.saturating_sub(7) as usize) as u16,
                0,
            ))
            .block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .title(" Collection backups "),
            ),
        rect,
    );
}
