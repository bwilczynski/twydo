use super::{dim, list_color, overlay_rect, theme, truncate};
use crate::lineedit;
use crate::listform::{ListField, ListForm, PALETTE};
use ratatui::{
    Frame,
    layout::Rect,
    style::Style,
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

/// The card's width before it is fitted to the screen.
const WIDTH: u16 = 76;
const PRESETS: &str = "  (Left/Right: presets)";
const COLOR: &str = "Color: ";
/// A swatch and the space after it.
const SWATCH_WIDTH: usize = 3;
/// `#RRGGBB` and the cursor after it.
const HEX_WIDTH: usize = 8;

type Rgb = (u8, u8, u8);

/// A block in the colour itself, grey for a list without one; hollow when the value is no colour.
fn swatch(color: Option<Option<Rgb>>) -> Span<'static> {
    match color {
        Some(c) => Span::styled("██", Style::new().fg(list_color(c))),
        None => Span::styled("░░", dim()),
    }
}

/// A labelled colour of a pending save, `None` when there is none. The swatch is left out where
/// it would wrap a line of `width` cells and push the rows below it off a short card.
fn color_line(label: &str, color: Option<&str>, width: usize) -> Line<'static> {
    let value = color.unwrap_or("(none)").to_string();
    let mut line = vec![Span::raw(label.to_string())];
    if label.width() + SWATCH_WIDTH + value.width() <= width {
        let parsed = color.map_or(Some(None), |c| twydo_core::vdir::parse_color(c).map(Some));
        line.extend([swatch(parsed), Span::raw(" ")]);
    }
    line.push(Span::raw(value));
    Line::from(line)
}

/// Every preset in its colour, under the value, with brackets around the current one.
fn preset_row(form: &ListForm) -> Line<'static> {
    // After the marker and the label, less the bracket: the first preset is under the swatch.
    let mut row = vec![Span::raw(" ".repeat(2 + COLOR.width() - 1))];
    for preset in PALETTE {
        let (open, close) = if preset.eq_ignore_ascii_case(&form.color) {
            ("[", "]")
        } else {
            (" ", " ")
        };
        row.extend([
            Span::raw(open),
            swatch(twydo_core::vdir::parse_color(preset).map(Some)),
            Span::raw(close),
        ]);
    }
    Line::from(row)
}

pub fn render(f: &mut Frame, area: Rect, form: &ListForm) {
    // Text width inside the border, after the `› ` marker.
    let inner = (WIDTH.min(area.width.saturating_sub(2)) as usize).saturating_sub(4);
    let accent = theme::accent();
    // A text field on one line, `lead` before its value: focused, with its cursor in view;
    // otherwise cut to fit.
    let value = |label: &str, lead: Vec<Span<'static>>, text: &str, field: ListField| {
        let selected = form.focus == field;
        let style = if selected { accent } else { Style::default() };
        let used = label.width() + lead.iter().map(|s| s.content.width()).sum::<usize>();
        let w = inner.saturating_sub(used);
        if w == 0 {
            // No cell left for the value: the label cut to fit, so the row stays one line.
            return vec![Span::styled(truncate(label, inner), style)];
        }
        let mut out = vec![Span::styled(label.to_string(), style)];
        out.extend(lead);
        if selected {
            out.extend(lineedit::window(text, form.caret(), w).spans(accent));
        } else {
            out.push(Span::raw(truncate(text, w)));
        }
        out
    };
    let width = |spans: &[Span]| spans.iter().map(|s| s.content.width()).sum::<usize>();
    let mut lines = vec![Line::styled(
        truncate(&format!("ID: {}", form.id), inner + 2),
        dim(),
    )];
    // The focused field's row, and the last row that belongs to it.
    let (mut focused, mut last) = (0, 0);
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
            ListField::Name => value("Name: ", vec![], &form.name, field),
            ListField::Color => {
                // The hex value goes first: without room for both, no swatch.
                let lead = if COLOR.width() + SWATCH_WIDTH + HEX_WIDTH <= inner {
                    vec![swatch(form.parsed_color().ok()), Span::raw(" ")]
                } else {
                    vec![]
                };
                let mut t = value(COLOR, lead, &form.color, field);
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
        let row = lines.len();
        lines.push(Line::from(line));
        if field == ListField::Color {
            let presets = preset_row(form);
            if presets.width() <= inner + 2 {
                lines.push(presets);
            }
        }
        if selected {
            (focused, last) = (row, lines.len() - 1);
        }
    }
    if form.operation.is_some() {
        if let Some(name) = &form.requested_name {
            lines.push(Line::raw(format!("Requested name: {name}")));
        }
        if let Some(color) = &form.requested_color {
            lines.push(color_line("Requested color: ", Some(color), inner + 2));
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
            lines.push(color_line("Server color: ", color.as_deref(), inner + 2));
        }
        // Unknown (an older record) shows nothing; absent says Keep Server removes the position.
        if let Some(order) = order {
            lines.push(Line::raw(format!(
                "Server position: {}",
                order.as_deref().unwrap_or("(none)")
            )));
        }
    }
    // Before the explanations, which a short card can do without.
    if form.busy {
        lines.push(Line::styled("Working…", theme::accent()));
    }
    if let Some(notice) = &form.notice {
        lines.push(Line::raw(notice.clone()));
    }
    if let Some(error) = &form.error {
        lines.push(Line::styled(error.clone(), theme::warning()));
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
    let rect = overlay_rect(
        area,
        WIDTH,
        (lines.len() * 2 + 2).min(u16::MAX as usize) as u16,
    );
    // The ID, the fields and the presets are one line each, so a short card scrolls by lines:
    // it shows the focused field, and the presets under it when both fit.
    let scroll = (last + 1)
        .saturating_sub(rect.height.saturating_sub(2) as usize)
        .min(focused);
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

pub fn deleted_lists(f: &mut Frame, area: Rect, panel: &crate::app::DeletedLists) {
    let mut lines = vec![
        Line::raw(
            "Copies of whole lists, made before each was deleted from the server. Automatic backups of tasks: :backups.",
        ),
        Line::raw("j/k select · Esc close · :export-deleted-list <id> <new directory>"),
        Line::raw(""),
    ];
    if panel.backups.is_empty() {
        lines.push(Line::styled("No list was deleted from here", dim()));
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
        "Every file can be exported. Putting a list back on the server is not possible yet.",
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
                    .title(" Deleted lists "),
            ),
        rect,
    );
}
