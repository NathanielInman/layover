//! The words the text hacks draw, all Layover's own, packed into WGSL
//! constants for `hacks/text.wgsl`.
//!
//! Nothing here comes from the desk: no titles, windows, lamps or files. A
//! text hack draws these lines or strings it generates, never free text
//! from the user (the line's privacy rule).

use crate::board::text_glyph;

/// A run of lines one hack reads, by name (`TEXT_<NAME>_FIRST`,
/// `TEXT_<NAME>_LINES` in WGSL).
pub struct Passage {
    pub name: &'static str,
    /// The longest a line may run, in characters.
    pub width: usize,
    pub lines: &'static [&'static str],
}

/// Lines a turntable page holds: the Turntable flips five at a time.
pub const PAGE_LINES: usize = 5;

pub const PASSAGES: &[Passage] = &[
    Passage {
        name: "CRAWL",
        width: 28,
        lines: &[
            "LAYOVER",
            "",
            "THE NIGHT LINE",
            "",
            "",
            "A QUIET HOUR ON THE LINE.",
            "THE LAST TRAIN HAS GONE",
            "THROUGH, AND THE LAMPS IN",
            "THE YARD ARE BURNING LOW.",
            "",
            "THE DESK IS RESTING. EVERY",
            "LAMP ON THE BAR HAS GONE",
            "DIM, AND THE SCREEN TAKES",
            "ITS TURN TO WANDER, SO NO",
            "LIGHT SITS TOO LONG IN ONE",
            "PLACE.",
            "",
            "FAR OFF A SIGNAL DROPS.",
            "A MAIL TRAIN CROSSES THE",
            "HILLS WITH ITS WINDOWS LIT,",
            "AND THE MOON CLIMBS OVER",
            "THE CUTTING.",
            "",
            "NOTHING HERE HOLDS STILL.",
            "THE WORDS DRIFT, THE COLORS",
            "TURN, AND EVERY PIXEL TAKES",
            "ITS SHARE OF THE WORK.",
            "",
            "WHEN YOU COME BACK, TOUCH",
            "ANY KEY. THE LINE WILL BE",
            "WAITING JUST WHERE YOU",
            "LEFT IT.",
            "",
            "",
            "",
        ],
    },
    Passage {
        name: "GLIDE",
        width: 26,
        lines: &[
            "NOTHING HOLDS STILL",
            "THE LAST TRAIN IS IN",
            "LAMPS LOW IN THE YARD",
            "ALL QUIET ON THE LINE",
            "THE DESK IS RESTING",
            "SIGNALS AT CAUTION",
            "WAITING FOR THE MAIL",
            "MIDNIGHT AT THE JUNCTION",
            "STEAM IN THE CUTTING",
            "THE MOON OVER THE SIDINGS",
            "A LONG WAY TO MORNING",
            "BACK IN A MOMENT",
        ],
    },
    Passage {
        name: "FLIP",
        width: 24,
        lines: &[
            "STATION NOTICES",
            "THE LAST TRAIN HAS GONE",
            "THE WAITING ROOM IS WARM",
            "TEA UNTIL MIDNIGHT",
            "LAMPS LOW TILL MORNING",
            "THE NIGHT TIMETABLE",
            "MAIL        02:10",
            "SLEEPER     03:45",
            "FREIGHT     04:20",
            "FIRST UP    05:55",
            "THE DESK IS RESTING",
            "EVERY LAMP IS DIM",
            "THE SCREEN WANDERS",
            "TOUCH ANY KEY",
            "TO COME BACK",
            "RULE ONE",
            "NOTHING HOLDS STILL",
            "THE COLORS TURN",
            "THE FRAME DRIFTS",
            "EVERY PIXEL SHARES",
        ],
    },
];

/// Every passage as WGSL constants: `TEXT_START` (where each line starts,
/// one past the last at the end), `TEXT_PACKED` (glyph indices, four to a
/// word, lowest byte first) and each passage's first line and line count.
pub fn text_wgsl() -> String {
    let mut starts = vec![0u32];
    let mut glyphs: Vec<u32> = Vec::new();
    let mut out = String::new();
    for p in PASSAGES {
        out += &format!(
            "const TEXT_{}_FIRST: u32 = {}u;\nconst TEXT_{}_LINES: u32 = {}u;\n",
            p.name,
            starts.len() - 1,
            p.name,
            p.lines.len()
        );
        for line in p.lines {
            glyphs.extend(line.chars().map(|c| text_glyph(c).unwrap_or(0)));
            starts.push(glyphs.len() as u32);
        }
    }
    let packed: Vec<String> = glyphs
        .chunks(4)
        .map(|c| c.iter().enumerate().fold(0u32, |w, (i, g)| w | g << (8 * i)))
        .map(|w| format!("{w}u"))
        .collect();
    let starts: Vec<String> = starts.iter().map(|s| format!("{s}u")).collect();
    out += &format!(
        "const TEXT_START: array<u32, {n}> = array<u32, {n}>({});\n",
        starts.join(", "),
        n = starts.len()
    );
    out += &format!(
        "const TEXT_PACKED: array<u32, {n}> = array<u32, {n}>({});\n",
        packed.join(", "),
        n = packed.len()
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_fits_and_the_font_draws_it() {
        for p in PASSAGES {
            assert!(!p.lines.is_empty(), "{} is empty", p.name);
            for line in p.lines {
                assert!(line.chars().count() <= p.width, "{}: `{line}` is too wide", p.name);
                for c in line.chars() {
                    assert!(text_glyph(c).is_some(), "{}: the font has no `{c}`", p.name);
                }
            }
        }
    }

    #[test]
    fn turntable_pages_are_whole() {
        let flip = PASSAGES.iter().find(|p| p.name == "FLIP").unwrap();
        assert_eq!(flip.lines.len() % PAGE_LINES, 0);
    }

    #[test]
    fn the_wgsl_names_every_passage_and_packs_four_to_a_word() {
        let w = text_wgsl();
        for p in PASSAGES {
            assert!(w.contains(&format!("TEXT_{}_FIRST", p.name)));
        }
        let lines: usize = PASSAGES.iter().map(|p| p.lines.len()).sum();
        assert!(w.contains(&format!("array<u32, {}>", lines + 1)));
        // "LAYOVER": L is 12, A 1, Y 25, O 15, packed lowest byte first.
        let first = 12 | 1 << 8 | 25 << 16 | 15 << 24;
        assert!(w.contains(&format!("({first}u, ")), "TEXT_PACKED opens with LAYO");
    }
}
