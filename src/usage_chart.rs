//! The chart uses the same filtered page as the detail list; unreported usage is displayed as zero.
use chrono::{Datelike, NaiveDate};
use gpui::{prelude::*, *};
use serde_json::Value;

struct Sample {
    tick: i64,
    label: String,
    tokens: u64,
}
fn samples(rows: &[Value]) -> Vec<Sample> {
    let mut samples: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            let label = row["period"].as_str()?;
            let tick = match label.len() {
                7 => {
                    let d = NaiveDate::parse_from_str(&format!("{label}-01"), "%Y-%m-%d").ok()?;
                    i64::from(d.year()) * 12 + i64::from(d.month0())
                }
                10 => i64::from(
                    NaiveDate::parse_from_str(label, "%Y-%m-%d")
                        .ok()?
                        .num_days_from_ce(),
                ),
                13 => {
                    chrono::NaiveDateTime::parse_from_str(&format!("{label}:00"), "%Y-%m-%d %H:%M")
                        .ok()?
                        .and_utc()
                        .timestamp()
                        / 3600
                }
                _ => return None,
            };
            Some(Sample {
                tick,
                label: label.into(),
                tokens: row["tokens"].as_u64().unwrap_or_default(),
            })
        })
        .collect();
    samples.sort_by_key(|s| s.tick);
    samples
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
pub fn view(rows: &[Value]) -> Div {
    let data = samples(rows);
    let peak = data.iter().map(|s| s.tokens).max();
    let max = peak.unwrap_or(0).max(1);
    let labels = match (data.first(), data.last()) {
        (Some(f), Some(l)) if f.tick != l.tick => vec![f.label.clone(), l.label.clone()],
        (Some(f), _) => vec![f.label.clone()],
        _ => vec![],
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
            let (Some(first), Some(last)) = (data.first(), data.last()) else {
                return;
            };
            let mut run = vec![];
            for sample in &data {
                let x = if first.tick == last.tick {
                    0.5
                } else {
                    (sample.tick - first.tick) as f32 / (last.tick - first.tick) as f32
                };
                run.push(point(
                    left + width * x,
                    bottom - height * (sample.tokens as f32 / max as f32),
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
                        .child(peak.map(|_| axis(max)).unwrap_or_default())
                        .child("0"),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h(px(150.))
                        .child(plot)
                        .when(peak.is_none(), |p| {
                            p.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_sm()
                                    .text_color(rgb(0x667b83))
                                    .child("暂无用量记录"),
                            )
                        }),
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
    use super::samples;
    use serde_json::json;
    #[test]
    fn orders_buckets_and_counts_unreported_tokens_as_zero() {
        for (a, b, gap) in [
            ("2026-01-31 23", "2026-02-01 01", 2),
            ("2026-11-30", "2026-12-03", 3),
            ("2025-12", "2026-02", 2),
        ] {
            let v = samples(&[
                json!({"period":b,"tokens":8}),
                json!({"period":a,"tokens":null}),
            ]);
            assert_eq!(v[0].tokens, 0);
            assert_eq!(v[1].tokens, 8);
            assert_eq!(v[1].tick - v[0].tick, gap)
        }
    }
}
