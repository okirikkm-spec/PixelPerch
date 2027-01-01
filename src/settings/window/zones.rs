//! Searchable clock zone list, using Settings' usual scrolling and touch handling.
use super::*;
use crate::clock_zone::{self, Zone};

pub(super) const STEP: f32 = 42.0;

pub(super) struct Picker {
    pub prior_scroll: f32,
    pub query: String,
    pub matches: Vec<&'static Zone>,
}

impl Picker {
    pub fn new(prior_scroll: f32) -> Self {
        Self { prior_scroll, query: String::new(), matches: clock_zone::zones().iter().collect() }
    }

    pub fn input(&mut self, ch: char) {
        match ch {
            '\x08' => { self.query.pop(); }
            c if !c.is_control() && self.query.len() < 128 => self.query.push(c),
            _ => return,
        }
        let q = self.query.trim().to_lowercase();
        self.matches = clock_zone::zones().iter().filter(|z| {
            q.is_empty() || z.label.to_lowercase().contains(&q) || z.key.to_lowercase().contains(&q)
        }).collect();
    }

    pub fn height(&self) -> f32 {
        (self.matches.len() + 1) as f32 * STEP
    }
}

impl View {
    pub(super) fn draw_zone_control(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let cur = clock_zone::find(&self.cfg.general.clock_zone);
        let name = cur.map_or_else(|| tr("Same as Windows"), |z| z.label.as_str());
        let b = RectF { x: r.x + INSET, y: r.y + 57.0, w: r.w - 2.0 * INSET, h: 34.0 };
        p.round_rect(b, R_CONTROL, lit(0x10, self.ptr.look(b)));
        p.round_rect_stroke(b, R_CONTROL, 1.0, faint(0x18));
        p.text(name, RectF { x: b.x + 12.0, w: b.w - 52.0, ..b }, &TextStyle { size: 13.0, color: WHITE, ..Default::default() });
        p.icon('\u{E76C}', RectF { x: b.x + b.w - 32.0, w: 24.0, ..b }, 12.0, WHITE);
        hits.push((r, Hit::OpenZones));
    }

    pub(super) fn draw_zones(&self, p: &mut Painter, picker: &Picker, hits: &mut Vec<(RectF, Hit)>) {
        let (x, w) = (SIDEBAR_W + PAD, self.content_w());
        let title = TextStyle { size: 26.0, weight: 600, color: WHITE, ..Default::default() };
        p.text(tr("Time zone"), RectF { x, y: 14.0, w, h: 36.0 }, &title);
        let cancel = widgets::button(p, &self.ptr, x, 58.0, tr("Cancel"));
        hits.push((cancel, Hit::CloseZones));
        let field = RectF { x: x + cancel.w + 12.0, w: w - cancel.w - 12.0, ..cancel };
        p.round_rect(field, R_CONTROL, faint(0x12));
        p.round_rect_stroke(field, R_CONTROL, 1.0, p.theme.accent);
        let st = TextStyle { size: 13.0, color: WHITE, ..Default::default() };
        let empty = picker.query.is_empty();
        let words = if empty { tr("Search") } else { &picker.query };
        let color = if empty { faint(0xBC) } else { WHITE };
        p.icon('\u{E721}', RectF { x: field.x + 6.0, w: 24.0, ..field }, 13.0, color);
        p.text(words, RectF { x: field.x + 34.0, w: field.w - 66.0, ..field }, &TextStyle { color, ..st });
        if !empty {
            let clear = RectF { x: field.x + field.w - 30.0, w: 30.0, ..field };
            p.icon('\u{E711}', clear, 12.0, WHITE);
            hits.push((clear, Hit::ClearZones));
        }

        let current = clock_zone::find(&self.cfg.general.clock_zone).map_or("system", |z| z.key.as_str());
        let bottom = self.size.1;
        p.push_clip(RectF { x: x - 2.0, y: TOP, w: w + 4.0, h: (bottom - TOP).max(0.0) });
        let system = ("system", tr("Same as Windows"));
        let rows = std::iter::once(system).chain(picker.matches.iter().map(|z| (z.key.as_str(), z.label.as_str())));
        for (i, (key, label)) in rows.enumerate() {
            let y = TOP + i as f32 * STEP - self.scroll;
            if y >= bottom { break; }
            if y + STEP <= TOP { continue; }
            let r = RectF { x, y: y + 2.0, w, h: STEP - 6.0 };
            widgets::chip(p, &self.ptr, r, label, None, current == key);
            let top = r.y.max(TOP);
            hits.push((RectF { y: top, h: (r.y + r.h - top).max(0.0), ..r }, Hit::SetZone(key)));
        }
        if picker.matches.is_empty() {
            p.text(tr("No matches"), RectF { x, y: TOP + STEP, w, h: STEP }, &st);
        }
        p.pop_clip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_and_save_a_windows_zone_without_altering_other_settings() {
        let mut picker = Picker::new(0.0);
        for c in "russian standard time".chars() { picker.input(c); }
        let zone = picker.matches.iter().find(|z| z.key == "Russian Standard Time").unwrap();
        let text = crate::settings::edit::set_value("[general]\nlanguage = \"ru\"\n", "general", "clock_zone", &toml_string(&zone.key));
        let c = config::parse(&text).unwrap();
        assert_eq!(c.general.clock_zone, zone.key);
        assert_eq!(c.general.language, "ru");
        assert_eq!(Config::default().general.clock_zone, "system");
    }
}
