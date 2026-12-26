use anyhow::{Context, Result};
use ab_glyph::FontRef;
use chrono::Local;
use elgato_streamdeck::{
    images::convert_image_with_format,
    StreamDeck,
};
use image::{DynamicImage, Rgb, RgbImage};
use imageproc::drawing::draw_text_mut;

pub fn render(
    device: &StreamDeck,
    panel: &str,
    page: usize,
    total_pages: usize,
) -> Result<()> {
    let font = FontRef::try_from_slice(
        include_bytes!("../assets/font.ttf")
    )?;

    let mut image = RgbImage::from_pixel(
        248,
        58,
        Rgb([12, 14, 18]),
    );

    let time = Local::now().format("%H:%M").to_string();

    draw_text_mut(
        &mut image,
        Rgb([255, 255, 255]),
        12, 5,
        22.0,
        &font,
        panel,
    );

    draw_text_mut(
        &mut image,
        Rgb([150, 155, 165]),
        12, 32,
        15.0,
        &font,
        &format!("Page {} / {}", page + 1, total_pages),
    );

    draw_text_mut(
        &mut image,
        Rgb([255, 255, 255]),
        174, 15,
        24.0,
        &font,
        &time,
    );

    let format = device
        .kind()
        .lcd_image_format()
        .context("Device does not support an auxiliary LCD")?;

    let data = convert_image_with_format(
        format,
        DynamicImage::ImageRgb8(image),
    )?;

    device.write_lcd_fill(&data)?;
    device.flush()?;

    Ok(())
}
