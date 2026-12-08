//! The chart uses the same filtered page as the detail list; unreported usage is displayed as zero.
use chrono::{Datelike, NaiveDate};
use gpui::{prelude::*, *};
use serde_json::Value;

// Keep only observed values in memory. Missing ticks are zero, even across long gaps.
struct Series {
    first: i64,
    last: i64,
    labels: [String; 2],
    observed: std::collections::BTreeMap<i64, u64>,
}
fn tick(period: &str, date: chrono::NaiveDateTime) -> i64 {
    match period {
        "month" => i64::from(date.year()) * 12 + i64::from(date.month0()),
        "day" => i64::from(date.date().num_days_from_ce()),
        "hour" => date.and_utc().timestamp().div_euclid(3600),
        _ => unreachable!(),
    }
}
fn parse_period(period: &str, label: &str) -> Option<chrono::NaiveDateTime> {
    match period {
        "month" => NaiveDate::parse_from_str(&format!("{label}-01"), "%Y-%m-%d")
            .ok()?
            .and_hms_opt(0, 0, 0),
        "day" => NaiveDate::parse_from_str(label, "%Y-%m-%d")
            .ok()?
            .and_hms_opt(0, 0, 0),
        "hour" => {
            chrono::NaiveDateTime::parse_from_str(&format!("{label}:00"), "%Y-%m-%d %H:%M").ok()
        }
        _ => None,
    }
}
fn tick_label(period: &str, t: i64) -> String {
    match period {
        "month" => format!("{:04}-{:02}", t.div_euclid(12), t.rem_euclid(12) + 1),
        "day" => NaiveDate::from_num_days_from_ce_opt(t as i32)
            .unwrap()
            .to_string(),
        "hour" => chrono::DateTime::from_timestamp(t * 3600, 0)
            .unwrap()
            .format("%Y-%m-%d %H")
            .to_string(),
        _ => unreachable!(),
    }
}
fn series(
    rows: &[Value],
    period: &str,
    first_page: bool,
    more: bool,
    now: chrono::NaiveDateTime,
) -> Series {
    let observed: std::collections::BTreeMap<_, _> = rows
        .iter()
        .filter_map(|row| {
            let t = tick(period, parse_period(period, row["period"].as_str()?)?);
            Some((t, row["tokens"].as_u64().unwrap_or_default()))
        })
        .collect();
    let current = tick(period, now);
    let mut last = observed.last_key_value().map_or(current, |(&t, _)| t);
    if first_page {
        last = last.max(current);
    }
    let mut first = observed.first_key_value().map_or(last - 23, |(&t, _)| t);
    // Only pad before the oldest row when there is no previous history to misrepresent.
    if first_page && !more {
        first = first.min(last - 23);
    }
    Series {
        first,
        last,
        labels: [tick_label(period, first), tick_label(period, last)],
        observed,
    }
}
impl Series {
    fn tokens(&self, t: i64) -> u64 {
        self.observed.get(&t).copied().unwrap_or_default()
    }
    // If multiple empty buckets occupy the same pixel, drawing them all is redundant.
    // Always retain real samples and their immediate zero neighbours for the line shape.
    fn visible_ticks(&self, width: usize) -> Vec<i64> {
        let step = ((self.last - self.first) / width.max(1) as i64).max(1) as usize;
        let mut ticks: Vec<_> = (self.first..=self.last).step_by(step).collect();
        if step > 1 {
            ticks.push(self.last);
            for &t in self.observed.keys() {
                ticks.extend((t - 1).max(self.first)..=(t + 1).min(self.last));
            }
            ticks.sort_unstable();
            ticks.dedup();
        }
        ticks
    }
}
fn axis(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}
fn paint_run(points: &[Point<Pixels>], bottom: Pixels, window: &mut Window) {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    if points.len() > 1 {
        let mut area = PathBuilder::fill();
        area.move_to(point(first.x, bottom));
        let mut line = PathBuilder::stroke(px(2.5));
        line.move_to(*first);
        for (i, p) in points.iter().enumerate() {
            area.line_to(*p);
            if i > 0 {
                line.line_to(*p)
            }
        }
        area.line_to(point(last.x, bottom));
        area.close();
        if let Ok(path) = area.build() {
            window.paint_path(
                path,
                linear_gradient(
                    180.,
                    linear_color_stop(rgba(0x169b8960), 0.),
                    linear_color_stop(rgba(0x169b890e), 1.),
                ),
            )
        }
        if let Ok(path) = line.build() {
            window.paint_path(path, rgb(super::ACCENT))
        }
    }
    for &p in points {
        window.paint_quad(quad(
            Bounds::new(p - point(px(3.), px(3.)), size(px(6.), px(6.))),
            px(3.),
            rgb(super::ACCENT),
            px(0.),
            transparent_black(),
            BorderStyle::default(),
        ));
    }
}
pub fn view(rows: &[Value], period: &str, first_page: bool, more: bool) -> Div {
    let data = series(
        rows,
        period,
        first_page,
        more,
        chrono::Local::now().naive_local(),
    );
    let max = data.observed.values().copied().max().unwrap_or(0).max(1);
    let labels = if data.first == data.last {
        vec![data.labels[0].clone()]
    } else {
        data.labels.to_vec()
    };
    let plot = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let left = bounds.left() + px(4.);
            let top = bounds.top() + px(4.);
            let width = (bounds.size.width - px(8.)).max(px(0.));
            let height = bounds.size.height - px(8.);
            let bottom = top + height;
            for fraction in [0., 0.5, 1.] {
                window.paint_quad(fill(
                    Bounds::new(point(left, top + height * fraction), size(width, px(1.))),
                    rgb(0xdce9e7),
                ))
            }
            let mut run = vec![];
            for tick in data.visible_ticks(f32::from(width) as usize) {
                let x = if data.first == data.last {
                    0.5
                } else {
                    (tick - data.first) as f32 / (data.last - data.first) as f32
                };
                run.push(point(
                    left + width * x,
                    bottom - height * (data.tokens(tick) as f32 / max as f32),
                ));
            }
            paint_run(&run, bottom, window);
        },
    )
    .size_full();
    div()
        .flex()
        .flex_col()
        .gap_2()
        .py_2()
        .child(div().text_sm().child("Token 用量趋势 · 总量"))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .w(px(52.))
                        .flex_shrink_0()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .text_xs()
                        .text_color(rgb(0x667b83))
                        .child(axis(max))
                        .child("0"),
                )
                .child(div().relative().flex_1().min_w_0().h(px(150.)).child(plot)),
        )
        .child(
            div()
                .ml(px(60.))
                .flex()
                .when(labels.len() == 1, |d| d.justify_center())
                .when(labels.len() > 1, |d| d.justify_between())
                .text_xs()
                .text_color(rgb(0x667b83))
                .children(labels),
        )
}
#[cfg(test)]
mod tests {
    use super::{parse_period, series, tick_label};
    use serde_json::json;
    #[test]
    fn fills_every_bucket_between_records() {
        for (period, a, mid, b) in [
            ("hour", "2026-01-31 23", "2026-02-01 00", "2026-02-01 01"),
            ("day", "2024-02-28", "2024-02-29", "2024-03-01"),
            ("month", "2025-12", "2026-01", "2026-02"),
        ] {
            let data = series(
                &[
                    json!({"period":b,"tokens":8}),
                    json!({"period":a,"tokens":3}),
                ],
                period,
                false,
                true,
                parse_period(period, b).unwrap(),
            );
            assert_eq!(data.labels, [a, b]);
            let ticks = data.visible_ticks(100);
            assert_eq!(
                ticks.iter().map(|&t| data.tokens(t)).collect::<Vec<_>>(),
                [3, 0, 8]
            );
            assert_eq!(tick_label(period, ticks[1]), mid);
        }
    }
    #[test]
    fn empty_and_sparse_first_pages_reach_the_current_bucket() {
        let now = parse_period("day", "2026-12-08").unwrap();
        for rows in [vec![], vec![json!({"period":"2026-12-06","tokens":null})]] {
            let data = series(&rows, "day", true, false, now);
            assert_eq!(data.labels, ["2026-11-15", "2026-12-08"]);
            let ticks = data.visible_ticks(100);
            assert_eq!(ticks.len(), 24);
            assert!(ticks.iter().all(|&t| data.tokens(t) == 0));
        }
    }
}
