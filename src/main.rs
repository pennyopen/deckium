mod infobar;
use chrono::Local;
use anyhow::{Context, Result};
use elgato_streamdeck::{
    new_hidapi, list_devices, StreamDeck, DeviceStateUpdate,
};
use image::{DynamicImage, Rgb, RgbImage};
use std::sync::Arc;
use std::time::Duration;

const COLORS: [[u8; 3]; 8] = [
    [239, 68, 68],
    [249, 115, 22],
    [234, 179, 8],
    [34, 197, 94],
    [6, 182, 212],
    [59, 130, 246],
    [139, 92, 246],
    [236, 72, 153],
];

fn set_color(
    device: &StreamDeck,
    key: u8,
    color: [u8; 3],
) -> Result<()> {
    let image = RgbImage::from_pixel(96, 96, Rgb(color));

    device.set_button_image(
        key,
        DynamicImage::ImageRgb8(image),
    )?;

    Ok(())
}

fn main() -> Result<()> {
    let hid = new_hidapi()?;

    let (kind, serial) = list_devices(&hid)
        .into_iter()
        .next()
        .context("No Stream Deck detected")?;

    let device = Arc::new(
        StreamDeck::connect(&hid, kind, &serial)?
    );

    println!("Connected: {:?}", kind);

    device.set_brightness(50)?;

    for (index, color) in COLORS.iter().enumerate() {
        set_color(&device, index as u8, *color)?;
    }

    device.flush()?;

    let reader = device.get_reader();

    let panels = ["Home", "Development", "System"];
    let mut page = 0usize;

    let mut last_time = Local::now().format("%H:%M").to_string();

    infobar::render(
        &device,
        panels[page],
        page,
        panels.len(),
    )?;

    device.set_touchpoint_color(0, 100, 100, 100)?;
    device.set_touchpoint_color(1, 100, 100, 100)?;

    println!("Listening for input events...");

    loop {
        let events = reader.read(
            Some(Duration::from_millis(100))
        )?;

        let mut changed = false;

        for event in events {
            match event {
                DeviceStateUpdate::ButtonDown(key) => {
                    println!("Button {} pressed", key);

                    set_color(&device, key, [255, 255, 255])?;
                    changed = true;
                }

                DeviceStateUpdate::ButtonUp(key) => {
                    println!("Button {} released", key);

                    if let Some(color) = COLORS.get(key as usize) {
                        set_color(&device, key, *color)?;
                        changed = true;
                    }
                }

                DeviceStateUpdate::TouchPointDown(point) => {
                    match point {
                        0 => {
                            page = (page + panels.len() - 1) % panels.len();
                        }
                        1 => {
                            page = (page + 1) % panels.len();
                        }
                        _ => {}
                    }

                    infobar::render(
                        &device,
                        panels[page],
                        page,
                        panels.len(),
                    )?;
                }

                DeviceStateUpdate::TouchPointUp(point) => {
                    println!("Touch point {} released", point);
                }

                _ => {}
            }
        }

        if changed {
            device.flush()?;
        }

        let current_time = Local::now().format("%H:%M").to_string();

        if current_time != last_time {
            last_time = current_time;

            infobar::render(
                &device,
                panels[page],
                page,
                panels.len(),
            )?;
        }
    }
}
