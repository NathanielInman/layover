//! Turns the bar's stylesheet into the drawer's color tokens, so the drawer
//! looks like it grew out of the bar. Only tokens the bar actually defines
//! are overridden; the rest keep the built-in theme.

use layover_core::config::Config;
use layover_core::waybar::BarTheme;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba(pub f64, pub f64, pub f64, pub f64);

impl Rgba {
    pub fn css(self) -> String {
        format!(
            "rgba({}, {}, {}, {:.3})",
            (self.0 * 255.0).round() as u8,
            (self.1 * 255.0).round() as u8,
            (self.2 * 255.0).round() as u8,
            self.3
        )
    }

    pub fn mix(self, o: Rgba, t: f64) -> Rgba {
        Rgba(
            self.0 + (o.0 - self.0) * t,
            self.1 + (o.1 - self.1) * t,
            self.2 + (o.2 - self.2) * t,
            self.3 + (o.3 - self.3) * t,
        )
    }

    pub fn with_alpha(self, a: f64) -> Rgba {
        Rgba(self.0, self.1, self.2, a)
    }
}

/// Reads `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb(...)` and `rgba(...)`.
pub fn parse_color(s: &str) -> Option<Rgba> {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix('#') {
        let h = |i: usize, n: usize| {
            u8::from_str_radix(&hex[i..i + n], 16)
                .ok()
                .map(|v| if n == 1 { v * 17 } else { v } as f64 / 255.0)
        };
        return match hex.len() {
            3 => Some(Rgba(h(0, 1)?, h(1, 1)?, h(2, 1)?, 1.0)),
            6 => Some(Rgba(h(0, 2)?, h(2, 2)?, h(4, 2)?, 1.0)),
            8 => Some(Rgba(h(0, 2)?, h(2, 2)?, h(4, 2)?, h(6, 2)?)),
            _ => None,
        };
    }
    let inner = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb("))?.strip_suffix(')')?;
    let parts: Vec<f64> = inner.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    match parts.as_slice() {
        [r, g, b] => Some(Rgba(r / 255.0, g / 255.0, b / 255.0, 1.0)),
        [r, g, b, a] => Some(Rgba(r / 255.0, g / 255.0, b / 255.0, *a)),
        _ => None,
    }
}

/// The text contrast every color that draws words keeps (WCAG AA), with a
/// little room for rounding to 8 bits.
const TEXT: f64 = 4.55;
/// What dim text aims for, so it stays above disabled text.
const DIM: f64 = 5.2;

/// WCAG relative luminance.
fn luminance(c: Rgba) -> f64 {
    let lin = |v: f64| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c.0) + 0.7152 * lin(c.1) + 0.0722 * lin(c.2)
}

/// WCAG contrast of two opaque colors, 1 to 21.
pub fn contrast(a: Rgba, b: Rgba) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `top` painted over an opaque `under`.
fn over(top: Rgba, under: Rgba) -> Rgba {
    under.mix(top.with_alpha(1.0), top.3).with_alpha(1.0)
}

/// The least contrast `c` has on any of `surfaces`.
fn worst(c: Rgba, surfaces: &[Rgba]) -> f64 {
    surfaces.iter().map(|s| contrast(c, *s)).fold(21.0, f64::min)
}

/// `c`, moved toward black or white only as far as `want` contrast on every
/// one of `surfaces` (which may depend on the color itself: a chip is tinted
/// with its own state) needs. Where nothing reaches it, the best there is.
fn legible(c: Rgba, want: f64, surfaces: impl Fn(Rgba) -> Vec<Rgba>) -> Rgba {
    let mut best = (worst(c, &surfaces(c)), c);
    for step in 0..=100 {
        for end in [WHITE, BLACK] {
            let t = c.mix(end, step as f64 / 100.0).with_alpha(1.0);
            let t = Rgba(round(t.0), round(t.1), round(t.2), 1.0);
            let got = worst(t, &surfaces(t));
            if got >= want {
                return t;
            }
            if got > best.0 {
                best = (got, t);
            }
        }
    }
    best.1
}

const BLACK: Rgba = Rgba(0.0, 0.0, 0.0, 1.0);
const WHITE: Rgba = Rgba(1.0, 1.0, 1.0, 1.0);

/// The value an 8-bit channel can hold.
fn round(v: f64) -> f64 {
    (v * 255.0).round() / 255.0
}

/// The drawer's color tokens: `style.css` defines them, the bar replaces
/// some, and [`Palette::fit`] makes the result readable.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette(Vec<(String, Rgba)>);

impl Palette {
    /// The built-in theme's tokens, from `style.css`.
    pub fn built_in() -> Palette {
        let tokens = include_str!("style.css").lines().filter_map(|l| {
            let (name, value) = l.trim().strip_prefix("@define-color ")?.split_once(' ')?;
            Some((name.to_string(), parse_color(value.trim_end_matches(';'))?))
        });
        Palette(tokens.collect())
    }

    pub fn get(&self, name: &str) -> Rgba {
        self.0.iter().find(|(n, _)| n == name).map(|(_, c)| *c).unwrap_or(WHITE)
    }

    fn set(&mut self, name: &str, c: Rgba) {
        if let Some((_, v)) = self.0.iter_mut().find(|(n, _)| n == name) {
            *v = c;
        }
    }

    /// The token `name` over the panel, opaque. The panel is a little
    /// see-through, so it comes once over a black desktop and once over a
    /// white one.
    fn on_panel(&self, name: &str) -> Vec<Rgba> {
        [BLACK, WHITE]
            .into_iter()
            .map(|desktop| over(self.get(name), over(self.get("lo_panel"), desktop)))
            .collect()
    }

    /// What most text sits on: the panel, cards and wells.
    pub fn surfaces(&self) -> Vec<Rgba> {
        ["lo_panel", "lo_tile", "lo_well"].iter().flat_map(|n| self.on_panel(n)).collect()
    }

    /// `base` tinted with `share` of `c`, the way chips, cards and the
    /// picked weight take their state's color in `style.css`.
    fn tinted(&self, base: &str, c: Rgba, share: f64) -> Vec<Rgba> {
        self.on_panel(base).into_iter().map(|s| over(c.with_alpha(share), s)).collect()
    }

    /// What text in the state color `c` sits on: also its own chip and the
    /// loosened card.
    pub fn under_state(&self, c: Rgba) -> Vec<Rgba> {
        let mut out = self.surfaces();
        for share in [0.15, 0.05] {
            out.extend(self.tinted("lo_panel", c, share));
        }
        out
    }

    /// What plain text sits on: also hovered buttons and the tints of
    /// picked chips and weights and of a hold button under the pointer.
    pub fn under_fg(&self) -> Vec<Rgba> {
        let mut out = self.surfaces();
        out.extend(self.on_panel("lo_tile_hover"));
        for (base, token, share) in [
            ("lo_panel", "lo_accent", 0.16),
            ("lo_panel", "lo_held", 0.05),
            ("lo_well", "lo_bad", 0.22),
            ("lo_well", "lo_held", 0.2),
            ("lo_tile", "lo_held", 0.15),
        ] {
            out.extend(self.tinted(base, self.get(token), share));
        }
        out
    }

    /// What dim text sits on: also the state chip and the loosened card.
    pub fn under_dim(&self) -> Vec<Rgba> {
        let mut out = self.surfaces();
        out.extend(self.tinted("lo_panel", self.get("lo_fg"), 0.08));
        out.extend(self.tinted("lo_panel", self.get("lo_held"), 0.05));
        out
    }

    /// Moves the text and state colors until words reach 4.5:1 on every
    /// surface, dark theme or light. Colors that already do stay as they
    /// are.
    fn fit(&mut self) {
        // A hover or a well on the other side of the panel would leave no
        // color readable on both.
        let panel = self.get("lo_panel").with_alpha(1.0);
        let end = if contrast(panel, WHITE) >= contrast(panel, BLACK) { WHITE } else { BLACK };
        for (name, stand_in) in [
            ("lo_tile", panel.mix(end, 0.05)),
            ("lo_tile_hover", panel.mix(end, 0.1)),
            ("lo_well", panel.mix(if end == WHITE { BLACK } else { end }, 0.08)),
        ] {
            if contrast(over(self.get(name), panel), end) < 7.0 {
                self.set(name, stand_in);
            }
        }
        for name in ["lo_accent", "lo_held"] {
            let c = legible(self.get(name), TEXT, |c| self.under_state(c));
            self.set(name, c);
        }
        for name in ["lo_ok", "lo_bad", "lo_idle"] {
            let c = legible(self.get(name), TEXT, |_| self.surfaces());
            self.set(name, c);
        }
        let under = self.under_fg();
        self.set("lo_fg", legible(self.get("lo_fg"), TEXT, |_| under.clone()));
        let under = self.under_dim();
        self.set("lo_dim", legible(self.get("lo_dim"), DIM, |_| under.clone()));
        // Words on a filled accent: the darkest or lightest token that reads.
        let accent = self.get("lo_accent");
        let on = [self.get("lo_on_accent"), self.get("lo_well").with_alpha(1.0), BLACK, WHITE];
        let on = on.into_iter().find(|c| contrast(*c, accent) >= TEXT).unwrap_or(BLACK);
        self.set("lo_on_accent", on);
    }
}

/// The tokens with the bar's look and the config's accent laid over them,
/// then made readable.
pub fn palette(bar: Option<&BarTheme>, cfg: &Config) -> Palette {
    let mut p = Palette::built_in();
    if let Some(t) = bar.filter(|_| cfg.theme.from == "waybar") {
        // Only the bar's hue counts: a floating bar is often transparent
        // (rgba(.., 0)), and mixing that alpha into the tiles would make
        // the drawer see-through.
        let bg = t.background.as_deref().and_then(parse_color).map(|c| c.with_alpha(1.0));
        let fg = t.foreground.as_deref().and_then(parse_color).map(|c| c.with_alpha(1.0));
        if let Some(bg) = bg {
            let light = contrast(bg, BLACK) > contrast(bg, WHITE);
            p.set("lo_panel", bg.with_alpha(0.97));
            p.set("lo_well", bg.mix(BLACK, if light { 0.08 } else { 0.35 }));
        }
        if let Some(fg) = fg {
            p.set("lo_fg", fg);
            if let Some(bg) = bg {
                p.set("lo_dim", fg.mix(bg, 0.45));
                p.set("lo_idle", fg.mix(bg, 0.55));
                p.set("lo_tile", bg.mix(fg, 0.05));
                p.set("lo_tile_border", bg.mix(fg, 0.12));
                p.set("lo_border", bg.mix(fg, 0.25));
                p.set("lo_tile_hover", bg.mix(fg, 0.1));
            }
        }
        if let Some(b) = t.border.as_deref().and_then(parse_color) {
            p.set("lo_border", b);
        }
        if let Some(h) = t.hover.as_deref().and_then(parse_color) {
            p.set("lo_tile_hover", h);
        }
        // The bar's own accent and state colors, when it names them.
        for (name, token) in [
            ("frost", "lo_accent"),
            ("accent", "lo_accent"),
            ("green", "lo_ok"),
            ("yellow", "lo_held"),
            ("red", "lo_bad"),
        ] {
            if let Some(c) = t.colors.get(name).and_then(|c| parse_color(c)) {
                p.set(token, c);
            }
        }
    }
    if let Some(a) = cfg.theme.accent.as_deref().and_then(parse_color) {
        p.set("lo_accent", a);
    }
    p.fit();
    p
}

/// The CSS that layers the bar's look over the built-in theme: only the
/// tokens that differ from it.
pub fn css(bar: Option<&BarTheme>, cfg: &Config) -> String {
    let mut out = String::new();
    let built_in = Palette::built_in();
    for (name, c) in palette(bar, cfg).0 {
        if c != built_in.get(&name) {
            out.push_str(&format!("@define-color {name} {};\n", c.css()));
        }
    }
    let font = cfg
        .theme
        .font
        .clone()
        .or_else(|| bar.filter(|_| cfg.theme.from == "waybar").and_then(|t| t.font.clone()));
    if let Some(f) = font {
        let f = f.replace('"', "");
        out.push_str(&format!("window.layover {{ font-family: \"{f}\", monospace; }}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), Some(Rgba(1.0, 1.0, 1.0, 1.0)));
        assert_eq!(parse_color("#282A2E").unwrap().css(), "rgba(40, 42, 46, 1.000)");
        assert_eq!(parse_color("rgba(10, 20, 30, 0.5)").unwrap().3, 0.5);
        assert!(parse_color("teal").is_none());
    }

    #[test]
    fn follows_the_bar() {
        let t = layover_core::waybar::parse_style(
            "* { font-family: \"PragmataPro Liga\", monospace; }\nwindow#waybar { background: #282A2E; color: #C5C8C6; }",
        );
        let c = css(Some(&t), &Config::default());
        assert!(c.contains("@define-color lo_panel rgba(40, 42, 46, 0.970);"));
        assert!(c.contains("font-family: \"PragmataPro Liga\""));
        assert!(c.contains("window.layover"));
        let mut cfg = Config::default();
        cfg.theme.from = "none".into();
        assert!(css(Some(&t), &cfg).is_empty());
    }

    #[test]
    fn platform_bar() {
        let t = layover_core::waybar::parse_style(include_str!(
            "../../layover-core/fixtures/waybar-platform.css"
        ));
        let c = css(Some(&t), &Config::default());
        assert!(c.contains("@define-color lo_panel rgba(40, 42, 46, 0.970);"));
        // The bar's frost and yellow read on its panel: they stay.
        let p = palette(Some(&t), &Config::default());
        assert_eq!(p.get("lo_accent").css(), "rgba(136, 192, 208, 1.000)");
        assert_eq!(p.get("lo_held").css(), "rgba(235, 203, 139, 1.000)");
    }

    #[test]
    fn transparent_bar_keeps_an_opaque_drawer() {
        let t = layover_core::waybar::parse_style(
            "window#waybar { background: rgba(40, 42, 46, 0); color: #C5C8C6; }",
        );
        let c = css(Some(&t), &Config::default());
        assert!(c.contains("@define-color lo_panel rgba(40, 42, 46, 0.970);"));
        assert!(!c.contains(", 0.000)"), "no tile may inherit the bar's zero alpha: {c}");
    }

    #[test]
    fn contrast_is_wcags() {
        assert!((contrast(WHITE, BLACK) - 21.0).abs() < 1e-9);
        assert!((contrast(WHITE, WHITE) - 1.0).abs() < 1e-9);
        let gray = parse_color("#777777").unwrap();
        assert!((contrast(gray, WHITE) - 4.48).abs() < 0.01);
        assert_eq!(contrast(gray, WHITE), contrast(WHITE, gray));
        assert_eq!(over(Rgba(1.0, 1.0, 1.0, 0.5), BLACK), Rgba(0.5, 0.5, 0.5, 1.0));
    }

    #[test]
    fn legible_moves_no_further_than_it_must() {
        let dark = |_| vec![parse_color("#1e2024").unwrap()];
        let fine = parse_color("#88c0d0").unwrap();
        assert_eq!(legible(fine, 4.5, dark).css(), fine.css(), "readable colors stay");
        let dim = parse_color("#555b64").unwrap();
        let fixed = legible(dim, 4.5, dark);
        let got = contrast(fixed, dark(WHITE)[0]);
        assert!((4.5..4.8).contains(&got), "{got}");
        // Amber on white gets darker, not lighter.
        let amber = parse_color("#ebcb8b").unwrap();
        let on_white = legible(amber, 4.5, |_| vec![WHITE]);
        assert!(luminance(on_white) < luminance(amber));
        assert!(contrast(on_white, WHITE) >= 4.5);
    }

    /// Every pair of text and what it sits on in `style.css`.
    fn assert_readable(p: &Palette, what: &str) {
        let check = |token: &str, on: &[Rgba], want: f64| {
            for s in on {
                let got = contrast(p.get(token), *s);
                assert!(got >= want, "{what}: {token} {:?} is {got:.2}:1 on {s:?}", p.get(token));
            }
        };
        for token in ["lo_accent", "lo_held"] {
            check(token, &p.under_state(p.get(token)), 4.5);
        }
        for token in ["lo_ok", "lo_bad", "lo_idle"] {
            check(token, &p.surfaces(), 4.5);
        }
        check("lo_fg", &p.under_fg(), 4.5);
        check("lo_dim", &p.under_dim(), 4.5);
        check("lo_on_accent", &[p.get("lo_accent")], 4.5);
        // The day strip's armed stretches are a state color: 3:1.
        for s in p.surfaces() {
            let armed = over(p.get("lo_idle").with_alpha(0.85), s);
            assert!(contrast(armed, s) >= 3.0, "{what}: armed {:.2}", contrast(armed, s));
        }
    }

    fn bar(css: &str) -> Palette {
        palette(Some(&layover_core::waybar::parse_style(css)), &Config::default())
    }

    #[test]
    fn words_read_in_every_theme() {
        let built_in = Palette::built_in();
        assert_eq!(built_in.0.len(), 14, "every token in style.css parses: {built_in:?}");
        assert_readable(&built_in, "built in");
        let mut fitted = built_in.clone();
        fitted.fit();
        assert_eq!(fitted, built_in, "the built-in theme needs no fixing");

        assert_readable(
            &bar(include_str!("../../layover-core/fixtures/waybar-platform.css")),
            "platform",
        );
        let nord = "@define-color accent #88c0d0; \n@define-color yellow #ebcb8b;\n\
                    @define-color green #a3be8c;\n@define-color red #bf616a;\n";
        for (what, rule) in [
            ("white", "window#waybar { background: #ffffff; color: #333333; }"),
            ("cream", "window#waybar { background: #fdf6e3; color: #657b83; }"),
            ("clear light", "window#waybar { background: rgba(240, 240, 240, 0); color: #222; }"),
            ("no text color", "window#waybar { background: #eceff4; }"),
            ("no background", "window#waybar { color: #222222; }"),
            ("black", "window#waybar { background: #000000; color: #666666; }"),
            ("nord", "window#waybar { background: #2e3440; color: #d8dee9; }"),
            (
                "dark hover on a light bar",
                "window#waybar { background: #fafafa; color: #222; }\n#clock:hover { background: #222222; }",
            ),
        ] {
            assert_readable(&bar(&format!("{nord}{rule}")), what);
        }
        let mut cfg = Config::default();
        cfg.theme.accent = Some("#203040".into());
        assert_readable(&palette(None, &cfg), "a dark accent from the config");
    }
}
