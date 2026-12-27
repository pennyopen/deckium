// Expects a companion to publish the JSON object described in plugins/README.md.
fn render(page, key, data) {
    if !data.contains("speed") {
        return #{heading: "Race Demo", detail: "Waiting for telemetry…", keys: []};
    }
    let accent = [106, 200, 255];
    let fuel_color = if data.fuel < 15 { [255, 112, 90] } else { [90, 225, 160] };
    let panel = #{
        heading: `Speed   ${data.speed} km/h`,
        detail: `Gear ${data.gear}   ·   ${data.rpm} RPM`,
        keys: [
            #{label: "Fuel", value: `${data.fuel}%`, gauge: data.fuel, accent: fuel_color},
            #{label: "Lights", value: if data.lights { "On" } else { "Off" },
              selected: data.lights, accent: accent}
        ]
    };
    if key == 1 { panel.command = "toggle_lights"; }
    panel
}
