//! Interactive token trend for the current model, period and page.
use chrono::{Datelike, NaiveDate};
use gpui::{prelude::*, *};
use serde_json::Value;

// Keep only observed values in memory. Missing ticks are zero, even across long gaps.
#[derive(Default)]
struct Bucket {
    tokens: u64,
    input: u64,
    output: u64,
    requests: u64,
    failed: u64,
    missing: u64,
}
struct Series {
    first: i64,
    last: i64,
    labels: [String; 2],
    observed: std::collections::BTreeMap<i64, Bucket>,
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
            let n = |key: &str| row[key].as_u64().unwrap_or_default();
            Some((
                t,
                Bucket {
                    tokens: n("tokens"),
                    input: n("input"),
                    output: n("output"),
                    requests: n("requests"),
                    failed: n("failed"),
                    missing: n("missing"),
                },
            ))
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
        self.observed.get(&t).map_or(0, |b| b.tokens)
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
// Pick among the points actually painted, including downsampled zero buckets.
fn nearest(ticks: &[i64], fraction: f32) -> usize {
    let target = ticks[0] as f64
        + (ticks[ticks.len() - 1] - ticks[0]) as f64 * f64::from(fraction.clamp(0., 1.));
    let right = ticks
        .partition_point(|&t| (t as f64) < target)
        .min(ticks.len() - 1);
    if right > 0 && target - ticks[right - 1] as f64 <= ticks[right] as f64 - target {
        right - 1
    } else {
        right
    }
}
/// Decimal token units, rounded to hundredths for display only.
pub(crate) fn compact_tokens(n: u64) -> String {
    if n < 1000 {
        return n.to_string();
    }
    let mut scale = 1000_u128;
    for unit in ["K", "M", "B", "T"] {
        let hundredths = (u128::from(n) * 100 + scale / 2) / scale;
        if hundredths < 100_000 || unit == "T" {
            let whole = hundredths / 100;
            let fraction = hundredths % 100;
            return match fraction {
                0 => format!("{whole}{unit}"),
                f if f % 10 == 0 => format!("{whole}.{}{unit}", f / 10),
                f => format!("{whole}.{f:02}{unit}"),
            };
        }
        scale *= 1000;
    }
    unreachable!("T is the largest display unit")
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
pub fn view(rows: &[Value], period: &'static str, first_page: bool, more: bool) -> Div {
    let data = series(
        rows,
        period,
        first_page,
        more,
        chrono::Local::now().naive_local(),
    );
    let max = data
        .observed
        .values()
        .map(|b| b.tokens)
        .max()
        .unwrap_or(0)
        .max(1);
    let labels = if data.first == data.last {
        vec![data.labels[0].clone()]
    } else {
        data.labels.to_vec()
    };
    let data = std::rc::Rc::new(data);
    let hover_data = data.clone();
    let plot = canvas(
        move |bounds, window, cx| {
            let mouse = window.mouse_position();
            let width = (bounds.size.width - px(8.)).max(px(0.));
            let ticks = hover_data.visible_ticks(f32::from(width) as usize);
            let tooltip = if bounds.contains(&mouse) && width > px(0.) {
                let fraction = f32::from(mouse.x - bounds.left() - px(4.)) / f32::from(width);
                let index = nearest(&ticks, fraction);
                let t = ticks[index];
                let empty = Bucket::default();
                let b = hover_data.observed.get(&t).unwrap_or(&empty);
                let mut tip = div()
                    .flex()
                    .flex_col()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(rgb(super::INK))
                    .text_color(rgb(0xffffff))
                    .text_xs()
                    .child(tick_label(period, t))
                    .child(format!("总量 {} Token", compact_tokens(b.tokens)))
                    .child(format!(
                        "输入 {} · 输出 {}",
                        compact_tokens(b.input),
                        compact_tokens(b.output)
                    ))
                    .child(format!(
                        "请求 {} · 失败 {} · 缺总量 {}",
                        b.requests, b.failed, b.missing
                    ))
                    .into_any_element();
                let measured = tip.layout_as_root(
                    size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                    window,
                    cx,
                );
                let x = if mouse.x + px(12.) + measured.width <= bounds.right() {
                    mouse.x + px(12.)
                } else {
                    (mouse.x - px(12.) - measured.width).max(bounds.left())
                };
                let y = mouse
                    .y
                    .min(bounds.bottom() - measured.height)
                    .max(bounds.top());
                tip.prepaint_at(point(x, y), window, cx);
                Some((index, tip))
            } else {
                None
            };
            (ticks, tooltip)
        },
        move |bounds, (ticks, tooltip), window, cx| {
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
            for tick in ticks {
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
            if let Some((index, mut tip)) = tooltip {
                let p = run[index];
                window.paint_quad(quad(
                    Bounds::new(p - point(px(4.), px(4.)), size(px(8.), px(8.))),
                    px(4.),
                    rgb(0xffffff),
                    px(2.),
                    rgb(super::ACCENT),
                    BorderStyle::default(),
                ));
                tip.paint(window, cx);
            }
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
                        .child(compact_tokens(max))
                        .child("0"),
                )
                .child(
                    div()
                        .id("usage-plot")
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h(px(150.))
                        .on_mouse_move(|_, w, _| w.refresh())
                        .on_hover(|_, w, _| w.refresh())
                        .child(plot),
                ),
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
    fn formats_decimal_token_units() {
        for (n, expected) in [
            (0, "0"),
            (999, "999"),
            (1000, "1K"),
            (1050, "1.05K"),
            (1245, "1.25K"),
            (12000, "12K"),
            (999994, "999.99K"),
            (999995, "1M"),
            (1_000_000, "1M"),
            (17_400_000, "17.4M"),
            (1_000_000_000, "1B"),
            (2_500_000_000_000, "2.5T"),
            (u64::MAX, "18446744.07T"),
        ] {
            assert_eq!(super::compact_tokens(n), expected);
        }
    }
    #[test]
    fn nearest_selects_visible_points() {
        let ticks = [10, 12, 20];
        for (f, i) in [(-0.2, 0), (0.2, 1), (0.55, 1), (0.8, 2), (1.2, 2)] {
            assert_eq!(super::nearest(&ticks, f), i);
        }
        assert_eq!(super::nearest(&[7], 0.5), 0);
    }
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
