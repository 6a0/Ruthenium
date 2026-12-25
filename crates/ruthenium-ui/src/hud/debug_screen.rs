//! The debug screen over the HUD (`DebugScreenOverlay`): its lines down both sides, the
//! charts at the bottom (`AbstractDebugChart` and the four that are one) and the light
//! map's picture.

use std::sync::Arc;

use ruthenium_assets::Font;
use ruthenium_protocol::nbt::Tag;
use ruthenium_protocol::text::Lang;
use ruthenium_sim::debug_screen::{DebugLines, SAMPLES, TickSample};

use super::text::{TextLine, characters};
use super::{HudLayout, WHITE, text_width};

/// Behind each line and chart.
const SHADE: u32 = 0x9050_5050;
const TEXT: u32 = 0xFFE0_E0E0;
const LINE: i32 = 9;
const MARGIN: i32 = 2;
const CHART: i32 = 60;
const GREEN: u32 = 0xFF00_FF00;
const YELLOW: u32 = 0xFFFF_FF00;
const RED: u32 = 0xFFFF_0000;
const CYAN: u32 = 0xFF00_FFFF;
const LIGHTMAP: i32 = 64;

/// The charts shown; one kind at a time.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum DebugCharts {
    #[default]
    None,
    Fps {
        /// The frames' times in nanoseconds, oldest first.
        frames: Vec<i64>,
        /// The frame rate limit, if there is one.
        limit: Option<u32>,
        /// The server's ticks, if it tells of them.
        ticks: Vec<TickSample>,
        /// The milliseconds a tick is to take.
        tick_ms: f32,
    },
    Network {
        /// Bytes received a tick.
        bandwidth: Vec<i64>,
        /// Milliseconds a round trip.
        ping: Vec<i64>,
    },
    Lightmap,
}

/// What the debug screen shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DebugScreenView {
    pub lines: DebugLines,
    pub charts: DebugCharts,
    /// `debugGuiScale`: -1 the GUI's, 0 half the largest, else a scale; never larger
    /// than the GUI's.
    pub scale: i32,
}

/// The scale the debug screen is drawn at in a GUI of scale `gui`, where `fits(max)` is
/// the largest scale up to `max` (0: any) that fits the window.
pub fn debug_scale(option: i32, gui: u32, fits: impl Fn(u32) -> u32) -> u32 {
    let wanted = match option {
        0 => fits(0) / 2,
        n => u32::try_from(n).map_or(gui, fits),
    };
    if (1..gui).contains(&wanted) {
        wanted
    } else {
        gui
    }
}

/// `Math.round`.
fn round(v: f64) -> i32 {
    (v + 0.5).floor() as i32
}

/// `AbstractDebugChart.getSampleColor`: from one colour to the next (`ARGB.srgbLerp`).
fn ramp(v: f64, stops: [(f64, u32); 3]) -> u32 {
    let [(min, a), (mid, b), (max, c)] = stops;
    let v = v.clamp(min, max);
    let (t, from, to) = if v < mid {
        ((v - min) / (mid - min), a, b)
    } else {
        ((v - mid) / (max - mid), b, c)
    };
    [24, 16, 8, 0].into_iter().fold(0, |out, shift| {
        let part = |c: u32| (c >> shift & 255) as i32;
        let v = part(from) + (t as f32 * (part(to) - part(from)) as f32).floor() as i32;
        out | (v as u32) << shift
    })
}

fn ms(nanos: f64) -> f64 {
    nanos / 1e6
}

fn ms_text(ms: f64) -> String {
    format!("{} ms", round(ms))
}

/// `BandwidthDebugChart.toDisplayStringInternal`.
fn rate_text(bytes: f64) -> String {
    if bytes >= 1_048_576.0 {
        format!("{:.1} MiB/s", bytes / 1_048_576.0)
    } else if bytes >= 1024.0 {
        format!("{:.1} KiB/s", bytes / 1024.0)
    } else {
        format!("{} B/s", bytes.floor() as i32)
    }
}

/// `BandwidthDebugChart.getSampleHeightInternal`: by the logarithm, up to a MiB/s.
fn rate_height(bytes: f64) -> i32 {
    round((bytes + 1.0).ln() * f64::from(CHART) / 1_048_576f64.ln())
}

/// Where a chart is.
#[derive(Clone, Copy)]
struct Place {
    left: i32,
    width: i32,
    bottom: i32,
}

impl HudLayout {
    /// Lays out the debug screen in a GUI of `width` by `height` (at its own scale);
    /// `lightmap` is the light map, `0x00BB_GGRR` by `sky << 4 | block`.
    pub fn debug_screen(
        &mut self,
        font: &Font,
        lang: &dyn Lang,
        view: &DebugScreenView,
        [width, height]: [i32; 2],
        lightmap: &[u32; 256],
    ) {
        self.clear();
        self.debug_lines(font, lang, &view.lines.left, |_| MARGIN);
        self.debug_lines(font, lang, &view.lines.right, |w| width - MARGIN - w);
        let chart = (SAMPLES as i32 + 2).min(width / 2);
        let left = Place {
            left: 0,
            width: chart,
            bottom: height,
        };
        let right = Place {
            left: width - chart,
            ..left
        };
        match &view.charts {
            DebugCharts::None => {}
            DebugCharts::Fps {
                frames,
                limit,
                ticks,
                tick_ms,
            } => {
                self.fps_chart(font, left, frames, *limit);
                if !ticks.is_empty() {
                    self.tps_chart(font, right, ticks, f64::from(*tick_ms));
                }
            }
            DebugCharts::Network { bandwidth, ping } => {
                self.bandwidth_chart(font, left, bandwidth);
                self.ping_chart(font, right, ping);
            }
            DebugCharts::Lightmap => {
                let (x, y) = (width - LIGHTMAP - MARGIN, height - LIGHTMAP - MARGIN);
                let end = LIGHTMAP + 1;
                self.over.fill(x - 1, y - 1, x + end, y + end, 0xFF00_0000);
                let cell = LIGHTMAP / 16;
                for (i, c) in lightmap.iter().enumerate() {
                    let (block, sky) = (i as i32 & 15, i as i32 >> 4);
                    // (The picture is drawn upside down: full sky light on top.)
                    let (x, y) = (x + block * cell, y + (15 - sky) * cell);
                    let argb = 0xFF00_0000 | (c & 255) << 16 | c & 0xFF00 | c >> 16 & 255;
                    self.over.fill(x, y, x + cell, y + cell, argb);
                }
            }
        }
    }

    /// `extractLines`: every line's shade, then the words.
    fn debug_lines(
        &mut self,
        font: &Font,
        lang: &dyn Lang,
        lines: &[String],
        left: impl Fn(i32) -> i32,
    ) {
        // (A line with formatting codes, or a plain one.)
        let laid: Vec<(usize, i32, Option<Arc<TextLine>>)> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.is_empty())
            .map(|(i, l)| {
                if l.contains('§') {
                    let chars = characters(&Tag::String(l.clone()), lang);
                    let line = Arc::new(TextLine::new(chars, font));
                    (i, line.width, Some(line))
                } else {
                    (i, text_width(font, l), None)
                }
            })
            .collect();
        for (i, w, _) in &laid {
            let (x, y) = (left(*w), MARGIN + LINE * *i as i32);
            self.over.fill(x - 1, y - 1, x + w + 1, y + LINE - 1, SHADE);
        }
        for (i, w, line) in laid {
            let (x, y) = (left(w), MARGIN + LINE * i as i32);
            match line {
                Some(line) => self.styled(&line, [0, 0], 1, x, y, TEXT, false),
                None => self.text(format_args!("{}", lines[i]), x, y, TEXT, false),
            }
        }
    }

    /// `horizontalLine` over a chart's width.
    fn chart_line(&mut self, p: Place, y: i32, color: u32) {
        self.over.fill(p.left, y, p.left + p.width, y + 1, color);
    }

    /// `extractStringWithShade`.
    fn chart_label(&mut self, font: &Font, text: &str, x: i32, y: i32) {
        let w = text_width(font, text);
        self.over.fill(x, y, x + w + 1, y + LINE, SHADE);
        self.text(format_args!("{text}"), x + 1, y + 1, TEXT, false);
    }

    /// `AbstractDebugChart.extractRenderState`: the shade, `bars` for each sample that
    /// fits (its x and which it is), the frame, and the least, the mean and the greatest
    /// of `value` over it. Samples come in from the left until the chart is full.
    fn chart(
        &mut self,
        font: &Font,
        p: Place,
        samples: usize,
        value: impl Fn(usize) -> i64,
        text: impl Fn(f64) -> String,
        mut bars: impl FnMut(&mut HudLayout, i32, usize),
    ) {
        let (top, right) = (p.bottom - CHART, p.left + p.width);
        self.over.fill(p.left, top, right, p.bottom, SHADE);
        let first = SAMPLES.saturating_sub((p.width - 2).max(0) as usize);
        let shown = first..samples.max(first);
        for i in shown.clone() {
            bars(self, p.left + (i - first) as i32 + 1, i);
        }
        self.chart_line(p, top, WHITE);
        self.chart_line(p, p.bottom - 1, WHITE);
        self.over.fill(p.left, top + 1, p.left + 1, p.bottom, WHITE);
        self.over.fill(right - 1, top + 1, right, p.bottom, WHITE);
        let values = || shown.clone().map(&value);
        if let (Some(min), Some(max)) = (values().min(), values().max()) {
            let mean = values().sum::<i64>() as f64 / shown.len() as f64;
            let y = top - LINE;
            let (min, mean, max) = (text(min as f64), text(mean), text(max as f64));
            self.text(format_args!("{min} min"), p.left + 2, y, TEXT, true);
            let mean = format!("{mean} avg");
            let x = p.left + p.width / 2 - text_width(font, &mean) / 2;
            self.text(format_args!("{mean}"), x, y, TEXT, true);
            let max = format!("{max} max");
            let x = right - text_width(font, &max) - 2;
            self.text(format_args!("{max}"), x, y, TEXT, true);
        }
    }

    /// A bar of a chart from `low` to `high` above its bottom.
    fn bar(&mut self, p: Place, x: i32, low: i32, high: i32, color: u32) {
        if low != high {
            self.over
                .fill(x, p.bottom - high, x + 1, p.bottom - low, color);
        }
    }

    /// `FpsDebugChart`.
    fn fps_chart(&mut self, font: &Font, p: Place, frames: &[i64], limit: Option<u32>) {
        let height = |nanos: f64| round(ms(nanos) * f64::from(CHART) / (1000.0 / 30.0));
        self.chart(
            font,
            p,
            frames.len(),
            |i| frames[i],
            |v| ms_text(ms(v)),
            |l, x, i| {
                let v = frames[i] as f64;
                let color = ramp(ms(v), [(0.0, GREEN), (28.0, YELLOW), (56.0, RED)]);
                l.bar(p, x, 0, height(v), color);
            },
        );
        self.chart_label(font, "30 fps", p.left + 1, p.bottom - CHART + 1);
        self.chart_label(font, "60 fps", p.left + 1, p.bottom - CHART / 2 + 1);
        self.chart_line(p, p.bottom - CHART / 2, WHITE);
        if let Some(limit) = limit.filter(|l| (1..=250).contains(l)) {
            self.chart_line(p, p.bottom - height(1e9 / f64::from(limit)) - 1, CYAN);
        }
    }

    /// `TpsDebugChart`: each tick's work, over it what the tick method, the tasks and the
    /// rest had of it.
    fn tps_chart(&mut self, font: &Font, p: Place, ticks: &[TickSample], tick_ms: f64) {
        let height = |nanos: i64| round(ms(nanos as f64) * f64::from(CHART) / tick_ms);
        self.chart(
            font,
            p,
            ticks.len(),
            |i| ticks[i][0] - ticks[i][3],
            |v| ms_text(ms(v)),
            |l, x, i| {
                let [full, method, tasks, idle] = ticks[i];
                let color = ramp(
                    ms(full as f64),
                    [
                        (tick_ms, GREEN),
                        (tick_ms * 1.125, YELLOW),
                        (tick_ms * 1.25, RED),
                    ],
                );
                l.bar(p, x, 0, height(full), color);
                let other = full - idle - method - tasks;
                let mut low = 0;
                for (part, color) in [
                    (method, 0xFF99_1111),
                    (tasks, 0xFFBA_995F),
                    (other, 0xFF5F_0E8C),
                ] {
                    let high = low + height(part);
                    l.bar(p, x, low, high, color);
                    low = high;
                }
            },
        );
        let label = format!("{:.1} tps", 1000.0 / tick_ms);
        self.chart_label(font, &label, p.left + 1, p.bottom - CHART + 1);
    }

    /// `PingDebugChart`.
    fn ping_chart(&mut self, font: &Font, p: Place, ping: &[i64]) {
        self.chart(
            font,
            p,
            ping.len(),
            |i| ping[i],
            ms_text,
            |l, x, i| {
                let v = ping[i] as f64;
                let color = ramp(v, [(0.0, GREEN), (250.0, YELLOW), (500.0, RED)]);
                l.bar(p, x, 0, round(v * f64::from(CHART) / 500.0), color);
            },
        );
        self.chart_label(font, "500 ms", p.left + 1, p.bottom - CHART + 1);
    }

    /// `BandwidthDebugChart`.
    fn bandwidth_chart(&mut self, font: &Font, p: Place, bytes: &[i64]) {
        self.chart(
            font,
            p,
            bytes.len(),
            |i| bytes[i],
            |v| rate_text(v * 20.0),
            |l, x, i| {
                let v = bytes[i] as f64 * 20.0;
                let stops = [(0.0, CYAN), (8192.0, 0xFFA0_A0FF), (10_485_760.0, RED)];
                l.bar(p, x, 0, rate_height(v), ramp(v, stops));
            },
        );
        for rate in [64.0, 1024.0, 16384.0] {
            let y = p.bottom - rate_height(rate);
            self.chart_label(font, &rate_text(rate), p.left + 1, y + 1);
            self.chart_line(p, y, WHITE);
        }
        let top = p.bottom - rate_height(1_048_576.0) + 1;
        self.chart_label(font, &rate_text(1_048_576.0), p.left + 1, top);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scale_is_half_the_largest_and_never_over_the_guis() {
        let fits = |max: u32| if max == 0 { 4 } else { max.min(4) };
        assert_eq!(debug_scale(0, 3, fits), 2);
        assert_eq!(debug_scale(-1, 3, fits), 3);
        assert_eq!(debug_scale(1, 3, fits), 1);
        assert_eq!(debug_scale(4, 3, fits), 3);
        // (Half of one is none: the GUI's.)
        assert_eq!(debug_scale(0, 1, |_| 1), 1);
    }

    #[test]
    fn a_samples_colour_runs_from_green_over_yellow_to_red() {
        let stops = [(0.0, GREEN), (28.0, YELLOW), (56.0, RED)];
        assert_eq!(ramp(-5.0, stops), GREEN);
        assert_eq!(ramp(14.0, stops), 0xFF7F_FF00);
        assert_eq!(ramp(28.0, stops), YELLOW);
        // (`Mth.floor` of a fall rounds it down.)
        assert_eq!(ramp(42.0, stops), 0xFFFF_7F00);
        assert_eq!(ramp(99.0, stops), RED);
    }

    #[test]
    fn a_rate_reads_in_its_unit_and_stands_by_its_logarithm() {
        assert_eq!(rate_text(63.9), "63 B/s");
        assert_eq!(rate_text(1536.0), "1.5 KiB/s");
        assert_eq!(rate_text(1_048_576.0), "1.0 MiB/s");
        assert_eq!(
            [0.0, 64.0, 1024.0, 16384.0, 1_048_576.0].map(rate_height),
            [0, 18, 30, 42, 60]
        );
    }
}
