// SPDX-License-Identifier: MPL-2.0
//! Small line icons on a 16-unit grid, scaled to the Neo's key display.
use ab_glyph::FontRef;
use image::{Rgb, RgbImage};
use imageproc::drawing::{draw_filled_circle_mut, draw_line_segment_mut, draw_text_mut, text_size};

#[derive(Clone, Copy, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Symbol {
    Search,
    Terminal,
    Branch,
    Split,
    Files,
    Folder,
    Extensions,
    Build,
    Problems,
}

impl Symbol {
    pub fn draw(self, image: &mut RgbImage, font: &FontRef, key: &super::Tile) {
        let color = Rgb(key.accent);
        let center = image.width() as i32 / 2;
        if self == Self::Problems {
            if let Some((errors, warnings)) = key.value.split_once(" / ") {
                for (value, x, rgb) in [
                    (errors, center / 2, [255, 104, 104]),
                    (warnings, center * 3 / 2, [255, 194, 81]),
                ] {
                    let size = crate::renderer::fit(font, value, 34., center as u32 - 4);
                    let left = x - text_size(size, font, value).0 as i32 / 2;
                    draw_text_mut(image, Rgb(rgb), left, 42, size, font, value);
                }
            }
            return;
        }
        let mut line = |points: &[(i32, i32)]| {
            let at = |(x, y): (i32, i32)| (center + 3 * (x - 8), 34 + 3 * y);
            for pair in points.windows(2) {
                let (x, y) = at(pair[0]);
                let (u, v) = at(pair[1]);
                for offset in -1..=1 {
                    let (dx, dy) = if (x - u).abs() > (y - v).abs() {
                        (0, offset)
                    } else {
                        (offset, 0)
                    };
                    draw_line_segment_mut(
                        image,
                        ((x + dx) as f32, (y + dy) as f32),
                        ((u + dx) as f32, (v + dy) as f32),
                        color,
                    );
                }
                draw_filled_circle_mut(image, (x, y), 1, color);
                draw_filled_circle_mut(image, (u, v), 1, color);
            }
        };
        match self {
            Self::Search => {
                line(&[(10, 10), (15, 15)]);
                let bg = *image.get_pixel(1, 35);
                draw_filled_circle_mut(image, (center - 5, 53), 16, color);
                draw_filled_circle_mut(image, (center - 5, 53), 13, bg);
            }
            Self::Terminal => {
                line(&[(1, 2), (15, 2), (15, 14), (1, 14), (1, 2)]);
                line(&[(4, 5), (7, 8), (4, 11)]);
                line(&[(9, 11), (12, 11)]);
            }
            Self::Branch => {
                line(&[(4, 5), (4, 11)]);
                line(&[(4, 10), (6, 8), (10, 8), (12, 6), (12, 5)]);
                for (x, y) in [(4, 3), (12, 3), (4, 13)] {
                    line(&[
                        (x - 2, y - 1),
                        (x - 1, y - 2),
                        (x + 1, y - 2),
                        (x + 2, y - 1),
                        (x + 2, y + 1),
                        (x + 1, y + 2),
                        (x - 1, y + 2),
                        (x - 2, y + 1),
                        (x - 2, y - 1),
                    ]);
                }
            }
            Self::Split => {
                line(&[(1, 2), (15, 2), (15, 14), (1, 14), (1, 2)]);
                line(&[(8, 2), (8, 14)]);
            }
            Self::Files => {
                line(&[(4, 5), (10, 5), (14, 9), (14, 15), (4, 15), (4, 5)]);
                line(&[(10, 5), (10, 9), (14, 9)]);
                line(&[(1, 11), (1, 1), (10, 1)]);
            }
            Self::Folder => line(&[(1, 3), (6, 3), (8, 5), (15, 5), (15, 14), (1, 14), (1, 3)]),
            Self::Extensions => {
                for (x, y) in [(1, 3), (1, 10), (8, 10)] {
                    line(&[(x, y), (x + 5, y), (x + 5, y + 5), (x, y + 5), (x, y)]);
                }
                line(&[(12, 1), (15, 4), (12, 7), (9, 4), (12, 1)]);
            }
            Self::Build => line(&[
                (1, 13),
                (8, 6),
                (8, 3),
                (10, 1),
                (13, 1),
                (10, 4),
                (12, 6),
                (15, 3),
                (15, 6),
                (13, 8),
                (10, 8),
                (3, 15),
                (1, 13),
            ]),
            Self::Problems => unreachable!(),
        }
    }
}
